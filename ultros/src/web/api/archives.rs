//! Public cold sale-history Parquet archive endpoints:
//!
//! - `GET /api/v1/archives/sales` — JSON manifest of available immutable yearly
//!   ZSTD Parquet dumps (`sales-YYYY.parquet`) with row counts, byte sizes,
//!   and SHA-256 checksums.
//! - `GET /api/v1/archives/sales/{filename}` — zero-copy streaming download
//!   (supports HTTP `Range` / resume via `tower_http::services::ServeFile`)
//!   with strict filename validation and immutable caching headers.

use std::path::{Path, PathBuf};

use axum::{
    Json,
    extract::{Path as AxumPath, Request},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use ultros_store::archive::{ArchiveManifest, is_valid_archive_filename, read_manifest};

use crate::web::error::WebError;

#[derive(Debug, Serialize)]
struct PublicArchiveEntry {
    year: i32,
    filename: String,
    download_url: String,
    row_count: u64,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Serialize)]
struct PublicArchiveManifest {
    format: String,
    compression: String,
    sort_order: String,
    entries: Vec<PublicArchiveEntry>,
}

fn resolve_archive_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("ULTROS_ARCHIVE_DIR")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    None
}

fn manifest_to_public(manifest: ArchiveManifest) -> PublicArchiveManifest {
    PublicArchiveManifest {
        format: manifest.format,
        compression: manifest.compression,
        sort_order: manifest.sort_order,
        entries: manifest
            .entries
            .into_iter()
            .map(|e| PublicArchiveEntry {
                download_url: format!("/api/v1/archives/sales/{}", e.filename),
                year: e.year,
                filename: e.filename,
                row_count: e.row_count,
                bytes: e.bytes,
                sha256: e.sha256,
            })
            .collect(),
    }
}

/// `GET /api/v1/archives/sales` — returns the public cold-archive manifest.
pub(crate) async fn get_sales_archive_manifest() -> Result<Response, WebError> {
    let dir = resolve_archive_dir().ok_or(WebError::NotFound)?;
    let manifest = tokio::task::spawn_blocking(move || read_manifest(&dir))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(anyhow::Error::from)?;
    let mut response = Json(manifest_to_public(manifest)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        super::public_cache_control(300, 3600, super::PUBLIC_STALE_IF_ERROR_SECS),
    );
    Ok(response)
}

/// `GET /api/v1/archives/sales/{filename}` — streams an immutable yearly
/// `sales-YYYY.parquet` archive with HTTP Range support.
pub(crate) async fn get_sales_archive_file(
    AxumPath(filename): AxumPath<String>,
    request: Request,
) -> Result<Response, WebError> {
    let dir = resolve_archive_dir().ok_or(WebError::NotFound)?;
    serve_archive_file_from(&dir, &filename, request).await
}

async fn serve_archive_file_from(
    dir: &Path,
    filename: &str,
    request: Request,
) -> Result<Response, WebError> {
    if !is_valid_archive_filename(filename) {
        return Err(WebError::BadRequest);
    }
    let path = dir.join(filename);
    let archive_dir = dir.to_path_buf();
    let manifest = tokio::task::spawn_blocking(move || read_manifest(&archive_dir))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(anyhow::Error::from)?;
    let meta = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|_| WebError::NotFound)?;
    if !meta.is_file()
        || !manifest
            .entries
            .iter()
            .any(|e| e.filename == filename && e.bytes == meta.len())
    {
        return Err(WebError::NotFound);
    }
    let Ok(served) = ServeFile::new_with_mime(&path, &mime_guess::mime::APPLICATION_OCTET_STREAM)
        .oneshot(request)
        .await;
    let mut response = served.into_response();
    if !response.status().is_success() {
        return Ok(response);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    if let Ok(disposition) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
    {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disposition);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn archive_file_rejects_traversal_and_serves_valid_parquet() {
        let dir = tempfile::tempdir().unwrap();
        let req = Request::builder()
            .uri("/api/v1/archives/sales/..%2Fsecret.parquet")
            .body(Body::empty())
            .unwrap();
        let err = serve_archive_file_from(dir.path(), "../secret.parquet", req)
            .await
            .unwrap_err();
        assert!(matches!(err, WebError::BadRequest));

        std::fs::write(dir.path().join("sales-2024.parquet"), b"PAR1testPAR1").unwrap();
        let req = Request::builder()
            .uri("/api/v1/archives/sales/sales-2024.parquet")
            .body(Body::empty())
            .unwrap();
        assert!(matches!(
            serve_archive_file_from(dir.path(), "sales-2024.parquet", req).await,
            Err(WebError::NotFound)
        ));
        ultros_store::archive::upsert_manifest_entry(
            dir.path(),
            ultros_store::archive::ArchiveYearEntry {
                year: 2024,
                filename: "sales-2024.parquet".into(),
                bytes: 12,
                row_count: 1,
                sha256: "a".repeat(64),
            },
        )
        .unwrap();
        let req = Request::builder()
            .uri("/api/v1/archives/sales/sales-2024.parquet")
            .header(header::RANGE, "bytes=0-3")
            .body(Body::empty())
            .unwrap();
        let resp = serve_archive_file_from(dir.path(), "sales-2024.parquet", req)
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes 0-3/12");
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );
    }
}
