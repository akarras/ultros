//! This router belongs exclusively to the private metrics listener on web
//! replicas. Static assets carry no data. Never accept credentials from a
//! query, cookie or form, or expose this listener through the public proxy.
use super::*;
use axum::{response::Html, routing::get};
use serde::Deserialize;
use serde_json::json;
use subtle::ConstantTimeEq;

pub(super) fn routes(controller: Controller) -> Router {
    Router::new()
        .route("/topcoat/api/state", get(status))
        .route(
            "/topcoat/api/change",
            post(change).layer(DefaultBodyLimit::max(2048)),
        )
        .route_layer(middleware::from_fn_with_state(
            controller.clone(),
            authorize,
        ))
        .route(
            "/topcoat",
            get(async || Html(include_str!("dashboard.html"))),
        )
        .route(
            "/topcoat/dashboard.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("dashboard.css"),
                )
            }),
        )
        .route(
            "/topcoat/dashboard.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("dashboard.js"),
                )
            }),
        )
        .layer(middleware::from_fn(protect))
        .with_state(controller)
}

async fn protect(req: Request, next: Next) -> Response {
    let response = next.run(req).await;
    ([
        (header::CACHE_CONTROL,"private, no-store"),
        (header::X_CONTENT_TYPE_OPTIONS,"nosniff"),
        (header::REFERRER_POLICY,"no-referrer"),
        (header::CONTENT_SECURITY_POLICY,"default-src 'none'; connect-src 'self'; style-src 'self'; script-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"),
    ],response).into_response()
}

async fn authorize(State(controller): State<Controller>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let supplied = values
        .next()
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(token_hash);
    if !supplied.is_some_and(|hash| bool::from(hash.ct_eq(&controller.0.token_hash)))
        || values.next().is_some()
        || headers
            .get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin")
        || req.uri().query().is_some()
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match timeout(Duration::from_secs(5), next.run(req)).await {
        Ok(response) => response,
        Err(_) => offline(),
    }
}

fn offline() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "Shared rollout storage is unavailable. Refresh before making a change.",
    )
        .into_response()
}

async fn get_plan(controller: &Controller) -> Option<Plan> {
    controller.0.db.control().await.ok()?.try_into().ok()
}

async fn status(State(controller): State<Controller>) -> Response {
    let inner = &controller.0;
    let Some(plan) = get_plan(&controller).await else {
        return offline();
    };
    let Ok(counts) = inner.db.counts().await else {
        return offline();
    };
    let Ok(arms) = inner.db.arms().await else {
        return offline();
    };
    let now = Utc::now().timestamp();
    let tools: Vec<_> = policy::tools()
        .map(|(tool, name)| {
            json!({
                "tool":tool,"name":name,"active":plan.active(tool,inner.gate,now).is_some()
            })
        })
        .collect();
    Json(json!({
        "now":now,"plan":plan,"tools":tools,"counts":counts,"arms":arms,
        "release":inner.gate.release,"can_start":inner.gate.can_start(),
        "local_revision":controller.current().map(|p| p.revision),
        "host":match inner.gate.host {Rollout::Off=>"off",Rollout::Cookie=>"cookie",Rollout::Assigned=>"assigned"},
        "gaps":ultros_app::workspace::MARKET_BETA_GAPS,
    })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    revision: i64,
    edit: policy::Edit,
}

fn conflict() -> Response {
    (
        StatusCode::CONFLICT,
        "Another operator changed this plan. Refresh to review it.",
    )
        .into_response()
}

async fn change(State(controller): State<Controller>, Json(update): Json<Change>) -> Response {
    let gate = controller.0.gate;
    if !gate.can_start()
        && matches!(
            update.edit,
            policy::Edit::Start { .. } | policy::Edit::Resize { .. }
        )
    {
        return (StatusCode::FORBIDDEN, "Automatic enrollment is locked.").into_response();
    }
    let Some(mut plan) = get_plan(&controller).await else {
        return offline();
    };
    if update.revision != plan.revision {
        return conflict();
    }
    if let Err(error) = plan.edit(update.edit, gate, Utc::now().timestamp()) {
        return (StatusCode::BAD_REQUEST, error).into_response();
    }
    let Ok(rules) = serde_json::to_value(&plan.rules) else {
        return offline();
    };
    match controller.0.db.replace(plan.revision, rules).await {
        Ok(true) => {
            tracing::info!(revision = plan.revision + 1, "Topcoat controls updated");
            controller.refresh().await;
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(false) => conflict(),
        Err(_) => offline(),
    }
}
