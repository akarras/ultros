//! Updates within one tool reuse the normal renderer and session. Never
//! count these reads as page visits or serve an editor inside the old shell.
use super::{Frame, HeaderMap, UserData, analysis, header};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;

pub(crate) fn requested(path: &str, headers: &HeaderMap) -> bool {
    if !headers.get("x-ultros-navigate").is_some_and(|v| v == "1") {
        return false;
    }
    let mut parts = path.trim_matches('/').split('/');
    match parts.next() {
        Some("item" | "currency-exchange") => parts.next().is_some(),
        Some("items") => matches!(parts.next(), None | Some("category")),
        Some(tool) => analysis::TOOLS.iter().any(|(name, _)| *name == tool),
        None => false,
    }
}

// A changed account requires new dialogs and navigation, even on public
// pages. The header cannot grant access or sign somebody in.
pub(crate) fn same_viewer(user: Option<&UserData>, headers: &HeaderMap) -> bool {
    let mut values = headers.get_all("x-ultros-viewer").iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return false;
    };
    match user {
        Some(user) => value == user.id.to_string().as_str(),
        None => value == "guest",
    }
}

#[derive(Serialize)]
struct Update<'a> {
    version: &'static str,
    readonly: bool,
    title: &'a str,
    description: &'a str,
    canonical: &'a str,
    classic: &'a str,
    styles: &'static [&'static str],
    primary: &'a str,
    secondary: &'a str,
    deferred: String,
}

pub(crate) async fn fragment(frame: Option<Frame>) -> Response {
    // A new document streams the controls before its results. After a
    // user action, commit one consistent snapshot over the visible one.
    let result = if let Some(page) = frame.and_then(|frame| frame.page) {
        Json(Update {
            version: env!("GIT_HASH"),
            readonly: ultros_server_core::lists_readonly::lists_readonly(),
            title: &page.title,
            description: &page.description,
            canonical: &page.canonical,
            classic: &page.classic_href,
            styles: page.styles,
            primary: &page.content,
            secondary: &page.secondary,
            deferred: match page.deferred {
                Some(part) => part.await,
                None => String::new(),
            },
        })
        .into_response()
    } else {
        StatusCode::CONFLICT.into_response()
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (
                header::VARY,
                "Cookie, Accept-Language, X-Ultros-Navigate, X-Ultros-Viewer, X-Ultros-Series",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        result,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supported_tool_requests_and_matching_viewers_can_update_in_place() {
        let mut h = HeaderMap::new();
        assert!(!requested("/item/5057", &h));
        h.insert("x-ultros-navigate", "1".parse().unwrap());
        for path in [
            "/item/Gilgamesh/5057",
            "/items",
            "/items/category/2",
            "/flip-finder/Faerie",
            "/currency-exchange/20",
        ] {
            assert!(requested(path, &h), "{path}");
        }
        for path in [
            "/",
            "/profile",
            "/list/4",
            "/items/jobset/SAM",
            "/plugin/connect",
        ] {
            assert!(!requested(path, &h), "{path}");
        }
        let user = UserData {
            id: 42,
            username: "Test".into(),
            avatar: String::new(),
        };
        assert!(!same_viewer(None, &h));
        h.insert("x-ultros-viewer", "guest".parse().unwrap());
        assert!(same_viewer(None, &h));
        assert!(!same_viewer(Some(&user), &h));
        h.insert("x-ultros-viewer", "42".parse().unwrap());
        assert!(!same_viewer(None, &h));
        assert!(same_viewer(Some(&user), &h));
        h.append("x-ultros-viewer", "42".parse().unwrap());
        assert!(!same_viewer(Some(&user), &h));
    }

    #[tokio::test]
    async fn a_renderer_change_requires_a_new_document() {
        let response = fragment(None).await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
}
