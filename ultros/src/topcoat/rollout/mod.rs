//! Operator opt-in is independent of the public Labs preference. Without
//! the private console configured, there is no DB traffic or trial middleware.
mod assignment;
mod observe;
mod operator;
mod policy;

#[cfg(test)]
mod tests;

use super::{Query, Rollout};
use crate::web::WebState;
pub(crate) use assignment::Landing;
use assignment::{Group, Ticket};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use chrono::Utc;
use cookie::Key;
pub(crate) use observe::{Choice, Observation};
pub(crate) use policy::preference;
use policy::{Gate, Mode, Plan, Rule};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use ultros_db::topcoat::Store;

const REFRESH: Duration = Duration::from_secs(2);
const STALE: Duration = Duration::from_secs(6);
const FIRST_WRITE_BUDGET: Duration = Duration::from_millis(100);
/// Long enough to wait out a stalled disk instead of dropping the batch.
const WRITE_BUDGET: Duration = Duration::from_secs(30);
const EXIT_WRITE_BUDGET: Duration = Duration::from_secs(2);

#[derive(Default)]
struct PolicyCache {
    read: Option<Instant>,
    plan: Option<Arc<Plan>>,
}

impl PolicyCache {
    fn update(&mut self, read: Instant, plan: Option<Plan>) {
        // An operator edit can refresh concurrently with the periodic poll.
        // Remember failures too, so an earlier, slower poll cannot reinstate
        // a plan after the most recent read failed.
        if self.read.is_some_and(|last| read < last) {
            return;
        }
        self.read = Some(read);
        self.plan = plan.map(Arc::new);
        metrics::gauge!("ultros_topcoat_policy_available").set(if self.plan.is_some() {
            1.0
        } else {
            0.0
        });
    }
}

struct Inner {
    db: Store,
    key: Key,
    token_hash: [u8; 32],
    first_write_budget: Duration,
    gate: Gate,
    cache: RwLock<PolicyCache>,
    buffer: observe::Buffer,
}

#[derive(Clone)]
pub(crate) struct Controller(Arc<Inner>);

fn token_hash(token: &str) -> Option<[u8; 32]> {
    ((32..=256).contains(&token.len()) && token.bytes().all(|c| c.is_ascii_graphic()))
        .then(|| Sha256::digest(token.as_bytes()).into())
}

impl Controller {
    pub(crate) fn configure(state: &WebState) -> Option<Self> {
        let token = std::env::var("ULTROS_TOPCOAT_OPERATOR_TOKEN").ok()?;
        let Some(token_hash) = token_hash(&token) else {
            tracing::warn!("Topcoat console disabled: invalid operator token length or characters");
            return None;
        };
        let controller = Self(Arc::new(Inner {
            db: Store(state.db.get_connection().clone()),
            key: state.key.clone(),
            token_hash,
            first_write_budget: FIRST_WRITE_BUDGET,
            gate: Gate::configured(),
            cache: RwLock::default(),
            buffer: observe::Buffer::default(),
        }));
        Some(controller)
    }

    pub(crate) fn private_routes(controller: Option<Self>) -> Router {
        controller.map(operator::routes).unwrap_or_default()
    }

    pub(crate) fn attach(controller: Option<Self>, app: Router) -> Router {
        let Some(this) = controller else { return app };
        // No beacon endpoint at all until the release is approved.
        let app = if this.0.gate.can_start() {
            app.route(
                "/market-beta/item-ready",
                post(report)
                    .layer(DefaultBodyLimit::max(128))
                    .with_state(this.clone()),
            )
        } else {
            app
        };
        app.layer(middleware::from_fn_with_state(this.clone(), auxiliary))
            .layer(Extension(this))
    }

    fn current(&self) -> Option<Arc<Plan>> {
        if !self.0.gate.can_start() {
            return None;
        }
        let cache = self.0.cache.read().ok()?;
        if cache.read?.elapsed() >= STALE {
            return None;
        }
        cache.plan.clone()
    }

    async fn refresh(&self) {
        if !self.0.gate.can_start() {
            return;
        }
        let read = Instant::now();
        let loaded = timeout(Duration::from_secs(1), self.0.db.control())
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|raw| Plan::try_from(raw).ok());
        let mut cache = self.0.cache.write().unwrap_or_else(|p| p.into_inner());
        cache.update(read, loaded);
    }

    /// The last write before exit. Bounded tightly so a slow database cannot
    /// hold up a deploy.
    pub(crate) async fn flush(&self) {
        self.flush_until(tokio::time::sleep(EXIT_WRITE_BUDGET))
            .await;
    }

    async fn flush_until(&self, deadline: impl Future<Output = ()>) {
        let (counts, deliveries) = self.0.buffer.drain();
        if counts.is_empty() && deliveries.is_empty() {
            return;
        }
        let saved = tokio::select! {
            biased;
            result = self.0.db.flush(&counts, &deliveries) => result.is_ok(),
            () = deadline => false,
        };
        if !saved {
            // An ambiguous commit cannot safely be retried as an increment.
            // A first delivery is only ever set once, so it can be, and a
            // study cannot be concluded while one is missing.
            metrics::counter!("ultros_topcoat_observations_lost_total")
                .increment(counts.iter().map(|c| c.events as u64).sum());
            tracing::warn!("Could not persist Topcoat observations");
            self.0.buffer.restore(deliveries);
        }
    }

    pub(crate) async fn maintain(controller: Option<Self>, token: CancellationToken) {
        let Some(this) = controller else { return };
        // Writes can wait out a stalled disk, so they run beside the policy
        // poll: a plan older than STALE stops applying.
        tokio::join!(this.poll(&token), this.write(&token));
    }

    async fn poll(&self, token: &CancellationToken) {
        let mut refresh = tokio::time::interval(REFRESH);
        refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                _ = refresh.tick(), if self.0.gate.can_start() => self.refresh().await,
            }
        }
    }

    async fn write(&self, token: &CancellationToken) {
        let mut flush = tokio::time::interval(Duration::from_secs(15));
        let mut prune = tokio::time::interval(Duration::from_secs(3600));
        flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                _ = flush.tick() => self.flush_until(async {
                    tokio::select! {
                        () = tokio::time::sleep(WRITE_BUDGET) => {}
                        () = async {
                            token.cancelled().await;
                            tokio::time::sleep(EXIT_WRITE_BUDGET).await;
                        } => {}
                    }
                }).await,
                _ = prune.tick() => if !matches!(timeout(Duration::from_secs(2),self.0.db.prune()).await,Ok(Ok(()))) {
                    tracing::warn!("Could not expire Topcoat measurements");
                },
            }
        }
    }

    fn returning(&self, headers: &HeaderMap, applies: impl Fn(&str) -> bool) -> bool {
        let Some(plan) = self.current() else {
            return false;
        };
        if preference(headers).is_some() || assignment::private_visit(headers) {
            return false;
        }
        let now = Utc::now().timestamp();
        plan.rules.iter().any(|r| {
            r.active(self.0.gate, now)
                && applies(&r.tool)
                && Ticket::read(r, headers, &self.0.key)
                    .ok()
                    .flatten()
                    .is_some_and(|t| t.group.selected(r.mode))
        })
    }

    pub(crate) fn restore_view(&self, uri: &Uri, headers: &HeaderMap) -> bool {
        self.returning(headers, |tool| policy::document(uri.path()) == Some(tool))
    }

    /// List sharing and group management post to the same handler. Only
    /// forms rendered on the list page belong to the list treatment.
    pub(super) fn list_sharing(&self, headers: &HeaderMap, action: &str) -> bool {
        matches!(
            action,
            "invite-list"
                | "revoke-list"
                | "share-user"
                | "unshare-user"
                | "share-group"
                | "unshare-group"
                | "share-role"
                | "unshare-role"
        ) && self.returning(headers, |tool| tool == "lists")
    }

    /// Classic client-side navigation can open Labs from any page. Show an
    /// exit even there, without enabling Topcoat across the rest of the app.
    pub(crate) fn show_exit(&self, headers: &HeaderMap) -> bool {
        self.returning(headers, |_| true)
    }
}

async fn auxiliary(State(controller): State<Controller>, mut req: Request, next: Next) -> Response {
    if !req.uri().path().starts_with("/market-beta/") {
        return next.run(req).await;
    }
    let preferences = req.uri().path() == "/market-beta/preferences";
    let private = assignment::private_visit(req.headers());
    let clear = if preferences {
        assignment::remove_tickets(req.headers())
    } else {
        vec![]
    };
    let prior = preference(req.headers());
    // The existing beta-only action handlers use the Labs cookie as a UI
    // availability check. Supply that signal on this internal request only.
    // No client preference, auth cookie, permission or user is changed.
    if controller.returning(req.headers(), |tool| {
        assignment::auxiliary(req.uri().path(), tool)
    }) {
        req.headers_mut()
            .append(header::COOKIE, HeaderValue::from_static("TOPCOAT=1"));
    }
    let mut response = next.run(req).await;
    if let Some(choice) = response.extensions_mut().remove::<Choice>() {
        for cookie in clear {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
        if private {
            return response;
        }
        let event = match (prior, choice) {
            (Some(true), Choice::Join) | (Some(false), Choice::Leave) => return response,
            (_, Choice::Join) => "join",
            (_, Choice::Leave) => "leave",
        };
        controller
            .0
            .buffer
            .record("labs", "preference", event, 0, Duration::ZERO);
    }
    response
}

#[derive(Default)]
pub(crate) struct Visit {
    pub selected: bool,
    pub measure: bool,
    pub cookie: Option<HeaderValue>,
    observation: Option<Observation>,
}

impl Visit {
    pub(crate) async fn decide(
        controller: Option<&Controller>,
        host: Rollout,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        landing: Landing<'_>,
    ) -> Self {
        let mut visit = Self {
            selected: host.selected(headers),
            ..Self::default()
        };
        let Some(controller) = controller else {
            return visit;
        };
        if host == Rollout::Off
            || method != Method::GET
            || assignment::private_visit(headers)
            || crate::web::plugin::browser::is_page(uri.path())
        {
            return visit;
        }
        let path = uri.path();
        let tool = policy::document(path);
        let nav = assignment::navigation(headers);
        if nav {
            visit.observation = Some(Observation {
                buffer: controller.0.buffer.clone(),
                tool: tool.unwrap_or("other"),
                source: if visit.selected { "labs" } else { "classic" },
                outcome: "complete",
                exposure: None,
            });
        }
        if host != Rollout::Cookie || preference(headers).is_some() {
            return visit;
        }
        let Some(tool) = tool else { return visit };
        let fragment = assignment::fragment(path, headers);
        if !nav && !fragment {
            return visit;
        }
        let now = Utc::now().timestamp();
        let plan = controller.current();
        let Some((plan, rule)) = plan
            .as_ref()
            .and_then(|p| p.active(tool, controller.0.gate, now).map(|r| (p, r)))
        else {
            // A subset of Classic page loads, useful as a ceiling for sample
            // planning. No cookie, randomization, beacon or unique identifier.
            if !fragment
                && landing.entrance(uri, tool)
                && let Some(obs) = visit.observation.as_mut()
            {
                obs.source = "candidate";
            }
            return visit;
        };
        let Ok(existing) = Ticket::read(rule, headers, &controller.0.key) else {
            return visit;
        };
        let ticket = match existing {
            Some(t) => t,
            None if rule.accepts_new(now) && !fragment && landing.entrance(uri, tool) => {
                let t = Ticket::fresh(rule);
                let Some(cookie) = t.issue(rule, &controller.0.key, now) else {
                    return visit;
                };
                if t.group != Group::Outside && rule.mode != Mode::Rollout {
                    // Only one insert per enrolled browser. No web request
                    // waits on a telemetry outage beyond the short deadline.
                    let saved = timeout(
                        controller.0.first_write_budget,
                        controller
                            .0
                            .db
                            .assign(plan.revision, &rule.study, &t.hash, t.group.arm()),
                    )
                    .await;
                    let Ok(Ok(Some(id))) = saved else {
                        // A timeout might race the commit. No cookie or arm
                        // is served in that case. A row without a subsequent
                        // delivery or client report blocks final inference.
                        metrics::counter!("ultros_topcoat_assignment_rejected_total").increment(1);
                        return visit;
                    };
                    if let Some(observation) = visit.observation.as_mut() {
                        observation.exposure = Some(id);
                    }
                    visit.measure = rule.tool == "item";
                }
                visit.cookie = Some(cookie);
                t
            }
            None => return visit,
        };
        if ticket.group == Group::Outside {
            return visit;
        }
        visit.selected = ticket.group.selected(rule.mode);
        if let Some(obs) = visit.observation.as_mut() {
            obs.source = source(rule, ticket.group);
        }
        visit
    }

    pub(crate) fn observation(
        &mut self,
        server: bool,
        uri: &Uri,
        _headers: &HeaderMap,
    ) -> Option<Observation> {
        let mut observation = self.observation.take()?;
        if self.selected && !server {
            observation.outcome = if Query::parse(uri).get("full") == "1" {
                "full"
            } else {
                "fallback"
            };
        }
        Some(observation)
    }
}

fn source(rule: &Rule, group: Group) -> &'static str {
    match (rule.mode, group) {
        (Mode::Rollout, _) => "rollout",
        (Mode::Aa, Group::Control) => "aa_control",
        (Mode::Aa, _) => "aa_variant",
        (Mode::Ab, Group::Control) => "ab_control",
        (Mode::Ab, _) => "ab_variant",
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultBody {
    result: String,
    ms: i32,
}

async fn report(
    State(controller): State<Controller>,
    headers: HeaderMap,
    Json(body): Json<ResultBody>,
) -> Response {
    if !matches!(
        body.result.as_str(),
        "price" | "empty" | "timeout" | "hidden"
    ) || !(0..=60000).contains(&body.ms)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if super::preferences::save::from_site(&headers).is_none()
        || preference(&headers).is_some()
        || assignment::private_visit(&headers)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(plan) = controller.current() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(rule) = plan.active("item", controller.0.gate, Utc::now().timestamp()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(Some(ticket)) = Ticket::read(rule, &headers, &controller.0.key) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if ticket.group == Group::Outside || rule.mode == Mode::Rollout {
        return StatusCode::NOT_FOUND.into_response();
    }
    match timeout(
        Duration::from_millis(500),
        controller
            .0
            .db
            .report(&rule.study, &ticket.hash, &body.result, body.ms),
    )
    .await
    {
        Ok(Ok(_)) => StatusCode::NO_CONTENT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
    .into_response()
}
