use super::*;
use axum::{body::Body, http::Request as HttpRequest};
use http_body_util::BodyExt;
use policy::{Edit, PARITY_RELEASE, Sizing};
use serde_json::{Value, json};
use tower::ServiceExt;

const OPERATOR: &str = "local-test-operator-key-never-use-this-in-a-deployment";
const ITEM: &str = "/item/Gilgamesh/5057";

fn reviewed() -> Gate {
    Gate {
        host: Rollout::Cookie,
        release: Some("test-only"),
    }
}

fn fresh(mode: Mode, percent: u8) -> Edit {
    Edit::Start {
        tool: "item".into(),
        mode,
        sizing: (mode == Mode::Ab).then_some(Sizing {
            baseline_tenths: 800,
            gain_tenths: 50,
        }),
        percent,
        days: 7,
    }
}

fn study(mode: Mode, percent: u8) -> Plan {
    let mut plan = Plan::default();
    plan.edit(fresh(mode, percent), reviewed(), Utc::now().timestamp())
        .unwrap();
    plan
}

fn test_controller(gate: Gate, plan: Plan, db: Store) -> Controller {
    Controller(Arc::new(Inner {
        gate,
        db,
        key: Key::generate(),
        token_hash: token_hash(OPERATOR).unwrap(),
        first_write_budget: FIRST_WRITE_BUDGET,
        cache: RwLock::new(PolicyCache {
            read: Some(Instant::now()),
            plan: Some(Arc::new(plan)),
        }),
        buffer: observe::Buffer::default(),
    }))
}

fn browser() -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, val) in [
        ("accept", "text/html,application/xhtml+xml"),
        ("user-agent", "Mozilla/5.0 Chrome/133 Safari/537.36"),
        ("sec-fetch-dest", "document"),
        ("sec-fetch-mode", "navigate"),
        ("accept-language", "en-US,en;q=0.9"),
    ] {
        headers.insert(name, val.parse().unwrap());
    }
    headers
}

fn landing() -> Landing<'static> {
    use ultros_api_types::{
        world::{Datacenter, Region, World, WorldData},
        world_helper::WorldHelper,
    };
    static WORLDS: std::sync::LazyLock<WorldHelper> = std::sync::LazyLock::new(|| {
        WorldHelper::new(WorldData {
            regions: vec![Region {
                id: 3,
                name: "North-America".into(),
                datacenters: vec![Datacenter {
                    id: 4,
                    region_id: 3,
                    name: "Aether".into(),
                    worlds: vec![World {
                        id: 1,
                        datacenter_id: 4,
                        name: "Gilgamesh".into(),
                    }],
                }],
            }],
        })
    });
    Landing {
        worlds: &WORLDS,
        signed_in: false,
    }
}

async fn visit(controller: &Controller, uri: &str, headers: &HeaderMap) -> Visit {
    Visit::decide(
        Some(controller),
        controller.0.gate.host,
        &Method::GET,
        &uri.parse().unwrap(),
        headers,
        landing(),
    )
    .await
}

#[test]
fn parity_is_a_code_lock_not_a_plan_or_host_setting() {
    assert_eq!(
        PARITY_RELEASE, None,
        "Replace this lock test only after full feature parity review"
    );
    for raw in ["1", "true", "yes", "on", "cookie"] {
        assert_eq!(Rollout::from_setting(Some(raw)), Rollout::Cookie);
    }
    for raw in [None, Some("off"), Some("100%"), Some("unknown")] {
        assert_eq!(Rollout::from_setting(raw), Rollout::Off);
    }
    let mut plan = study(Mode::Rollout, 100);
    for gate in [
        Gate {
            host: Rollout::Cookie,
            release: None,
        },
        Gate {
            host: Rollout::Off,
            ..reviewed()
        },
        Gate {
            host: Rollout::Assigned,
            ..reviewed()
        },
    ] {
        assert!(plan.active("item", gate, Utc::now().timestamp()).is_none());
        for mode in [Mode::Rollout, Mode::Aa, Mode::Ab] {
            assert!(plan.edit(fresh(mode, 100), gate, 42).is_err());
        }
        assert!(
            plan.edit(
                Edit::Resize {
                    tool: "item".into(),
                    percent: 100
                },
                gate,
                42
            )
            .is_err()
        );
    }
    assert!(
        plan.active(
            "item",
            Gate {
                release: Some("other"),
                ..reviewed()
            },
            Utc::now().timestamp()
        )
        .is_none()
    );
    plan.edit(Edit::StopAll, reviewed(), 42).unwrap();
    assert!(
        plan.active("item", reviewed(), Utc::now().timestamp())
            .is_none()
    );
}

#[test]
fn a_mixed_release_can_stop_but_never_replace_an_unexpired_study() {
    let mut plan = study(Mode::Ab, 20);
    let now = plan.rules[0].start;
    let next = Gate {
        release: Some("another-review"),
        ..reviewed()
    };
    assert!(plan.active("item", next, now).is_none());
    assert!(plan.edit(fresh(Mode::Rollout, 10), next, now).is_err());
    plan.edit(
        Edit::StopAll,
        Gate {
            release: None,
            ..next
        },
        now,
    )
    .unwrap();
    assert!(plan.active("item", reviewed(), now).is_none());
    plan.edit(fresh(Mode::Rollout, 10), next, now).unwrap();
    assert!(plan.active("item", next, now).is_some());
}

#[test]
fn rules_require_manual_start_valid_scope_coverage_and_expiry() {
    let gate = reviewed();
    let mut plan = Plan::default();
    for (tool, percent, days) in [
        ("plugin", 100, 7),
        ("item", 0, 7),
        ("item", 101, 7),
        ("item", 5, 0),
        ("item", 5, 29),
    ] {
        assert!(
            plan.edit(
                Edit::Start {
                    tool: tool.into(),
                    mode: Mode::Rollout,
                    sizing: None,
                    percent,
                    days
                },
                gate,
                100
            )
            .is_err()
        );
    }
    plan.edit(fresh(Mode::Ab, 20), gate, 100).unwrap();
    let first = plan.rules[0].clone();
    assert!(plan.active("item", gate, 99).is_none());
    assert!(plan.active("item", gate, 100).is_some());
    assert!(plan.active("item", gate, first.end).is_none());
    assert!(first.accepts_new(first.end - 121));
    assert!(!first.accepts_new(first.end - 120));
    assert!(plan.active("lists", gate, 100).is_none());
    assert!(plan.edit(fresh(Mode::Aa, 100), gate, 101).is_err());
    assert!(
        plan.edit(
            Edit::Resize {
                tool: "item".into(),
                percent: 30
            },
            gate,
            102
        )
        .is_err()
    );
    plan.edit(
        Edit::Stop {
            tool: "item".into(),
        },
        gate,
        103,
    )
    .unwrap();
    plan.edit(fresh(Mode::Rollout, 1), gate, 104).unwrap();
    let id = plan.rules[0].study.clone();
    assert_ne!(id, first.study);
    plan.edit(
        Edit::Resize {
            tool: "item".into(),
            percent: 5,
        },
        gate,
        105,
    )
    .unwrap();
    assert_eq!(plan.rules[0].study, id);
    assert_eq!(plan.rules[0].end, 104 + 7 * 86400);
    let invalid = ultros_db::topcoat::Control {
        revision: 1,
        rules: json!([first, first]),
    };
    assert!(Plan::try_from(invalid).is_err());
    assert!(serde_json::from_value::<Edit>(json!({"action":"start","tool":"item","mode":"ab","percent":100,"days":7,"release":"force"})).is_err());
}

#[test]
fn a_comparison_requires_valid_fixed_assumptions_before_starting() {
    for (mode, sizing) in [
        (Mode::Ab, None),
        (Mode::Ab, Some((0, 1))),
        (Mode::Ab, Some((800, 0))),
        (Mode::Ab, Some((800, 200))),
        (Mode::Ab, Some((u16::MAX, 500))),
        (Mode::Aa, Some((800, 50))),
        (Mode::Rollout, Some((800, 50))),
    ] {
        let mut plan = Plan::default();
        let edit = Edit::Start {
            tool: "item".into(),
            mode,
            sizing: sizing.map(|(baseline_tenths, gain_tenths)| Sizing {
                baseline_tenths,
                gain_tenths,
            }),
            percent: 10,
            days: 7,
        };
        assert!(plan.edit(edit, reviewed(), 100).is_err());
        assert!(plan.rules.is_empty());
    }
    let mut pending = study(Mode::Ab, 10);
    pending.rules[0].sizing = None;
    let corrupt = ultros_db::topcoat::Control {
        revision: 1,
        rules: json!(pending.rules),
    };
    assert!(Plan::try_from(corrupt).is_err());
}

#[test]
fn only_known_tool_urls_are_eligible() {
    for (path, key) in [
        (ITEM, "item"),
        ("/item/1", "item"),
        ("/items/category/Metal", "explorer"),
        ("/list/3", "lists"),
        ("/trends", "trends"),
        ("/flip-finder/Ultros", "flip-finder"),
        ("/", "home"),
    ] {
        assert_eq!(policy::document(path), Some(key));
    }
    for path in [
        "/item/refresh/1/2",
        "/item/0",
        "/item//3",
        "/item/anything",
        "/list/invite/x",
        "/list/device/3",
        "/settings",
        "/alerts",
        "/retainers/edit",
        "/profile",
        "/groups/42",
        "/plugin/approve",
        "/api/v1/lists",
        "/market-beta/preferences",
    ] {
        assert_eq!(policy::document(path), None, "{path}");
    }
    assert!(assignment::auxiliary(
        "/market-beta/trends/export.csv",
        "trends"
    ));
    assert!(!assignment::auxiliary(
        "/market-beta/trends/export.csv",
        "item"
    ));
    assert!(!assignment::auxiliary("/market-beta/profile", "item"));
    for (action, tool) in [
        ("market-book", "item"),
        ("table", "explorer"),
        ("pricing", "item"),
        ("pricing", "recipe-analyzer"),
        ("inventory/fc-crafting-analyzer.csv", "fc-crafting-analyzer"),
        ("retainers/1/report", "retainers"),
        ("list/4/project", "lists"),
        ("list/snapshot", "lists"),
        ("list/itinerary", "lists"),
        ("retainers/report", "retainers"),
    ] {
        let path = format!("/market-beta/{action}");
        assert!(assignment::auxiliary(&path, tool));
        assert!(!assignment::auxiliary(&path, "home"));
    }
    assert!(assignment::auxiliary(
        "/market-beta/notification-count",
        "item"
    ));
    assert!(assignment::auxiliary("/market-beta/sales", "home"));
    assert!(!assignment::auxiliary("/market-beta/sales", "item"));
    assert!(!assignment::auxiliary("/market-beta/alerts/1/push", "item"));
    assert!(!assignment::auxiliary("/market-beta/pricing", "lists"));
}

#[tokio::test]
async fn no_tracking_or_automatic_selection_before_parity_even_with_a_running_rule() {
    let locked = Gate {
        host: Rollout::Cookie,
        release: None,
    };
    let controller = test_controller(locked, study(Mode::Rollout, 100), Store(Default::default()));
    for (cookie, expected) in [
        ("", false),
        ("TOPCOAT=1", true),
        ("TOPCOAT=0", false),
        ("TOPCOAT=1; TOPCOAT=1", false),
    ] {
        let mut h = browser();
        h.insert(header::COOKIE, cookie.parse().unwrap());
        let v = visit(&controller, ITEM, &h).await;
        assert_eq!(v.selected, expected);
        assert!(!v.measure && v.cookie.is_none());
    }
    assert!(controller.current().is_none());
    assert!(
        !Visit::decide(
            None,
            Rollout::Cookie,
            &Method::GET,
            &ITEM.parse().unwrap(),
            &browser(),
            landing(),
        )
        .await
        .selected
    );
}

#[tokio::test]
async fn the_locked_planner_counts_requests_without_assigning_a_browser() {
    let c = test_controller(
        Gate {
            host: Rollout::Cookie,
            release: None,
        },
        Plan::default(),
        Store(Default::default()),
    );
    let mut h = browser();
    for (path, expected) in [
        (ITEM, "candidate"),
        ("/item/5057?lang=en", "candidate"),
        ("/item/UnknownWorld/5057", "classic"),
        ("/item/2147483647", "classic"),
        ("/item/5057?lang=ja", "candidate"),
        ("/item/5057?full=1", "classic"),
        ("/flip-finder/Gilgamesh", "candidate"),
        ("/flip-finder/UnknownWorld", "classic"),
        ("/list/42", "classic"),
        ("/settings", "classic"),
    ] {
        let v = visit(&c, path, &h).await;
        assert!(!v.selected && !v.measure && v.cookie.is_none());
        let observation = v.observation.unwrap();
        assert_eq!(observation.source, expected, "{path}");
        assert!(observation.exposure.is_none());
    }
    h.insert(header::COOKIE, "TOPCOAT=0".parse().unwrap());
    assert_eq!(
        visit(&c, ITEM, &h).await.observation.unwrap().source,
        "classic"
    );
    for key in ["sec-gpc", "dnt"] {
        let mut h = browser();
        h.insert(key, "1".parse().unwrap());
        assert!(visit(&c, ITEM, &h).await.observation.is_none());
    }
}

#[tokio::test]
async fn first_document_has_one_delivery_even_on_redirect_or_http_error() {
    use crate::web_metrics::{DocumentSample, track_metrics};
    use axum::routing::get;

    for (status, expected) in [
        (StatusCode::OK, "complete"),
        (StatusCode::TEMPORARY_REDIRECT, "redirect"),
        (StatusCode::NOT_FOUND, "http_error"),
        (StatusCode::SERVICE_UNAVAILABLE, "http_error"),
    ] {
        let buffer = observe::Buffer::default();
        let mut sample = DocumentSample::new(ITEM, false, false);
        sample.dashboard = Some(Observation {
            buffer: buffer.clone(),
            tool: "item",
            source: "aa_control",
            outcome: "complete",
            exposure: Some(42),
        });
        let app = Router::new()
            .route(
                ITEM,
                get(move || async move {
                    let mut response = (status, "body").into_response();
                    response.extensions_mut().insert(sample);
                    response
                }),
            )
            .layer(middleware::from_fn(track_metrics));
        let response = app
            .oneshot(HttpRequest::get(ITEM).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            "body"
        );
        let (counts, deliveries) = buffer.drain();
        assert_eq!((counts.len(), deliveries.len()), (1, 1));
        assert_eq!(counts[0].events, 1);
        assert_eq!(counts[0].outcome, expected);
        assert_eq!((deliveries[0].id, deliveries[0].outcome), (42, expected));
    }
}

/// Setting a first delivery twice is harmless, so a failed write keeps it for
/// the next one. The totals are increments and could be counted twice.
#[tokio::test]
async fn a_failed_flush_keeps_first_deliveries_but_never_repeats_totals() {
    // This store is disconnected, so every write fails.
    let c = test_controller(reviewed(), Plan::default(), Store(Default::default()));
    let first_visit = |id| Observation {
        buffer: c.0.buffer.clone(),
        tool: "market",
        source: "aa_control",
        outcome: "complete",
        exposure: Some(id),
    };
    first_visit(42).finish("complete", 1024, Duration::from_millis(36));
    c.flush().await;
    // Nothing else was recorded: the kept delivery is retried on its own.
    c.flush().await;
    first_visit(43).finish("dropped", 0, Duration::ZERO);

    let (counts, deliveries) = c.0.buffer.drain();
    assert_eq!(counts.iter().map(|c| c.events).sum::<i64>(), 1);
    assert_eq!(
        deliveries
            .iter()
            .map(|d| (d.id, d.outcome, d.elapsed_us))
            .collect::<Vec<_>>(),
        [(42, "complete", 36_000), (43, "dropped", 0)]
    );
}

#[tokio::test]
async fn list_treatment_includes_sharing_but_not_group_management_or_accepting_invites() {
    let mut plan = study(Mode::Rollout, 100);
    plan.rules[0].tool = "lists".into();
    let c = test_controller(reviewed(), plan, Store(Default::default()));
    let mut h = browser();
    assert!(!c.list_sharing(&h, "invite-list"));
    let joined = visit(&c, "/list", &h).await;
    let cookie = joined.cookie.unwrap();
    h.insert(
        header::COOKIE,
        cookie
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .parse()
            .unwrap(),
    );
    let share = visit(&c, "/list/123?share=1", &h).await;
    assert!(share.selected && share.cookie.is_none() && !share.measure);
    for action in ["invite-list", "share-user", "unshare-role", "share-group"] {
        assert!(c.list_sharing(&h, action));
    }
    for action in [
        "create",
        "accept-list",
        "accept-group",
        "invite-group",
        "delete",
    ] {
        assert!(!c.list_sharing(&h, action));
    }
    h.append(header::COOKIE, "TOPCOAT=0".parse().unwrap());
    assert!(!c.list_sharing(&h, "share-user"));
}

#[tokio::test]
async fn treatment_round_trip_respects_labs_and_is_stable_across_replicas() {
    let plan = study(Mode::Rollout, 100);
    let a = test_controller(reviewed(), plan.clone(), Store(Default::default()));
    let mut b = test_controller(reviewed(), plan, Store(Default::default()));
    Arc::get_mut(&mut b.0).unwrap().key = a.0.key.clone();
    let mut h = browser();
    let first = visit(&a, ITEM, &h).await;
    assert!(first.selected && !first.measure);
    let cookie = first.cookie.unwrap();
    let text = cookie.to_str().unwrap();
    for expected in [
        "__Host-ultros-study-item=",
        "Secure",
        "HttpOnly",
        "Path=/",
        "SameSite=Lax",
        "Max-Age=",
    ] {
        assert!(text.contains(expected), "{expected}")
    }
    assert!(!text.contains("TOPCOAT="));
    let pair = text.split(';').next().unwrap();
    h.insert(header::COOKIE, pair.parse().unwrap());
    let again = visit(&b, ITEM, &h).await;
    assert!(again.selected && again.cookie.is_none());
    assert!(!visit(&b, "/settings", &h).await.selected);
    assert!(b.show_exit(&h));
    assert!(!visit(&b, "/list/1", &h).await.selected);
    assert_eq!(assignment::remove_tickets(&h).len(), 1);
    let mut full = visit(&b, "/item/5057?full=1", &h).await;
    assert_eq!(
        full.observation(false, &"/item/5057?full=1".parse().unwrap(), &h)
            .unwrap()
            .outcome,
        "full"
    );
    for invalid in [
        "TOPCOAT=0",
        "TOPCOAT=invalid",
        "TOPCOAT =1",
        "TOPCOAT=1; TOPCOAT=0",
        pair,
    ] {
        let mut header = h.clone();
        header.append(header::COOKIE, invalid.parse().unwrap());
        let v = visit(&b, ITEM, &header).await;
        assert!(!v.selected && v.cookie.is_none());
        assert!(!b.show_exit(&header));
    }
    h.insert("x-ultros-market", "book".parse().unwrap());
    h.remove("sec-fetch-mode");
    let updated = visit(&b, ITEM, &h).await;
    assert!(updated.selected && updated.cookie.is_none() && updated.observation.is_none());
    b.0.cache.write().unwrap().read = Some(Instant::now() - STALE);
    assert!(!visit(&b, ITEM, &h).await.selected);
}

#[test]
fn a_slow_read_cannot_undo_a_stop_or_a_failed_refresh() {
    let mut cache = PolicyCache::default();
    let now = Instant::now();
    let earlier = now - Duration::from_millis(10);
    let old = study(Mode::Rollout, 100);
    cache.update(now, None);
    cache.update(earlier, Some(old.clone()));
    assert!(cache.plan.is_none());
    let mut stopped = old.clone();
    stopped
        .edit(Edit::StopAll, reviewed(), Utc::now().timestamp())
        .unwrap();
    cache.update(now + REFRESH, Some(stopped));
    cache.update(now, Some(old));
    assert!(cache.plan.unwrap().rules[0].stopped);
}

#[tokio::test]
async fn crawlers_preloads_overrides_language_and_privacy_signals_do_not_enroll() {
    let controller = test_controller(
        reviewed(),
        study(Mode::Rollout, 100),
        Store(Default::default()),
    );
    for (name, val) in [
        ("dnt", "1"),
        ("sec-gpc", "1"),
        ("user-agent", "Mozilla/5.0 Chrome/1.2 Googlebot"),
        ("user-agent", "curl/1"),
        ("purpose", "prefetch"),
        ("sec-purpose", "prefetch;prerender"),
        ("sec-fetch-mode", "cors"),
        ("sec-fetch-dest", "iframe"),
        ("x-ultros-market", "book"),
        ("cookie", "TOPCOAT=0"),
        ("cookie", "__Host-ultros-study-item=invalid"),
    ] {
        let mut h = browser();
        h.insert(name, val.parse().unwrap());
        let v = visit(&controller, ITEM, &h).await;
        assert!(
            !v.selected && v.cookie.is_none() && !v.measure,
            "{name}={val}"
        );
    }
    for path in [
        "/item/42?full=1",
        "/item/42?unknown=1",
        "/plugin",
        "/item/42?quality=hq",
    ] {
        let v = visit(&controller, path, &browser()).await;
        assert!(!v.selected && v.cookie.is_none());
    }
    // Non-English visits are eligible for Topcoat enrollment once localized.
    let mut de = browser();
    de.insert("accept-language", "de-DE".parse().unwrap());
    let de_visit = visit(&controller, ITEM, &de).await;
    assert!(de_visit.selected && de_visit.cookie.is_some());
    let fr_visit = visit(&controller, "/item/5057?lang=fr", &browser()).await;
    assert!(fr_visit.selected && fr_visit.cookie.is_some());
    let post = Visit::decide(
        Some(&controller),
        Rollout::Cookie,
        &Method::POST,
        &ITEM.parse().unwrap(),
        &browser(),
        landing(),
    )
    .await;
    assert!(!post.selected && post.cookie.is_none());
}

fn request(path: &str, token: Option<&str>, payload: Option<Value>) -> Request {
    let mut builder = HttpRequest::builder().uri(path);
    if let Some(key) = token {
        builder = builder.header("authorization", format!("Bearer {key}"));
    }
    if let Some(value) = payload {
        builder
            .method("POST")
            .header("content-type", "application/json")
            .body(Body::from(value.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    }
}

#[tokio::test]
async fn private_console_cannot_be_mounted_by_a_cookie_or_start_before_review() {
    for bad in [
        "",
        "tiny",
        "this is a token with spaces over thirty-two chars",
    ] {
        assert!(token_hash(bad).is_none());
    }
    let c = test_controller(
        Gate {
            host: Rollout::Cookie,
            release: None,
        },
        Plan::default(),
        Store(Default::default()),
    );
    let operator = Controller::private_routes(Some(c.clone()));
    let public = Controller::attach(Some(c), Router::new());
    for app in [Controller::private_routes(None), public] {
        for path in [
            "/topcoat",
            "/topcoat/api/state",
            "/topcoat/dashboard.js",
            "/market-beta/item-ready",
        ] {
            let r = app
                .clone()
                .oneshot(request(path, Some(OPERATOR), None))
                .await
                .unwrap();
            assert_eq!(r.status(), 404);
        }
    }
    let r = operator
        .clone()
        .oneshot(request("/topcoat", None, None))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(
        r.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    let page =
        String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!page.contains(OPERATOR));
    for key in [
        None,
        Some("bad"),
        Some("wrong-operator-token-with-at-least-32-bytes"),
    ] {
        let r = operator
            .clone()
            .oneshot(request("/topcoat/api/state", key, None))
            .await
            .unwrap();
        assert_eq!(r.status(), 401);
        assert!(
            r.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("no-store")
        );
    }
    let mut cross = request("/topcoat/api/state", Some(OPERATOR), None);
    cross
        .headers_mut()
        .insert("sec-fetch-site", "same-site".parse().unwrap());
    assert_eq!(operator.clone().oneshot(cross).await.unwrap().status(), 401);
    for edit in [
        json!({"action":"start","mode":"ab","percent":10,"tool":"item","days":7}),
        json!({"action":"resize","percent":100,"tool":"item"}),
    ] {
        let req = request(
            "/topcoat/api/change",
            Some(OPERATOR),
            Some(json!({"revision":0,"edit":edit})),
        );
        assert_eq!(operator.clone().oneshot(req).await.unwrap().status(), 403);
    }
    let r = operator
        .oneshot(request("/topcoat/api/state", Some(OPERATOR), None))
        .await
        .unwrap();
    assert_eq!(r.status(), 503);
}

/// Run against an isolated loopback PostgreSQL only. The web service is never
/// started with a parity bypass. This test injects its own approval in process.
#[tokio::test]
#[ignore = "requires a disposable ULTROS_TOPCOAT_TEST_DATABASE_URL"]
async fn replica_controls_assignment_reporting_and_rollback() -> anyhow::Result<()> {
    use migration::{Migrator, MigratorTrait};
    use sea_orm::{ConnectOptions, ConnectionTrait, Database, TransactionTrait};
    let url = std::env::var("ULTROS_TOPCOAT_TEST_DATABASE_URL")?;
    let parsed = url::Url::parse(&url)?;
    anyhow::ensure!(
        parsed.scheme() == "postgres"
            && parsed.host_str() == Some("127.0.0.1")
            && parsed.port().is_some()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.path().starts_with("/ultros_topcoat_")
            && parsed.path()[1..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "Use a dedicated loopback test database"
    );
    let schema = format!("tc_test_{}", uuid::Uuid::new_v4().simple());
    let admin = Database::connect(url.clone()).await?;
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await?;
    let mut options = ConnectOptions::new(url);
    options
        .set_schema_search_path(schema.clone())
        .max_connections(4);
    let db = Database::connect(options).await?;
    Migrator::up(&db, None).await?;
    let store = Store(db.clone());
    let mut first = test_controller(reviewed(), Plan::default(), store.clone());
    let mut second = test_controller(reviewed(), Plan::default(), store.clone());
    // Test round-trip correctness independently of a loaded test machine's
    // disk latency. The real deadline is exercised under a lock below.
    for c in [&mut first, &mut second] {
        Arc::get_mut(&mut c.0).unwrap().first_write_budget = Duration::from_secs(2);
    }
    Arc::get_mut(&mut second.0).unwrap().key = first.0.key.clone();
    let locked = test_controller(
        Gate {
            host: Rollout::Cookie,
            release: PARITY_RELEASE,
        },
        Plan::default(),
        store.clone(),
    );
    let op = Controller::private_routes(Some(first.clone()));
    let app = Controller::attach(Some(second.clone()), Router::new());
    let edit = |rev: u64, action: Value| {
        request(
            "/topcoat/api/change",
            Some(OPERATOR),
            Some(json!({"revision":rev,"edit":action})),
        )
    };
    let start = json!({"action":"start","tool":"item","mode":"ab","percent":100,"days":7,
        "sizing":{"baseline_tenths":800,"gain_tenths":50}});
    let response = op.clone().oneshot(edit(0, start.clone())).await?;
    assert_eq!(response.status(), 204);
    assert_eq!(op.clone().oneshot(edit(0, start)).await?.status(), 409);
    second.refresh().await;
    locked.refresh().await;
    let mut h = browser();
    let mut landing = visit(&first, ITEM, &h).await;
    assert!(landing.measure);
    assert_eq!(store.arms().await?[0].unconfirmed, 1);
    let observation = landing
        .observation(landing.selected, &ITEM.parse()?, &h)
        .unwrap();
    observation.finish("complete", 1024, Duration::from_millis(36));
    // Hold the table past the write deadline, as a stalled disk does. The
    // first delivery must still land once the database recovers.
    let stall = db.begin().await?;
    stall
        .execute_unprepared("LOCK TABLE topcoat_exposure IN ACCESS EXCLUSIVE MODE")
        .await?;
    first.flush().await;
    stall.rollback().await?;
    first.flush().await;
    let arms = store.arms().await?;
    assert_eq!((arms[0].delivered, arms[0].unconfirmed), (1, 0));
    // The interrupted totals are dropped or landed once, never added twice.
    assert!(store.counts().await?.iter().all(|c| c.events == 1));
    let issued = landing.cookie.unwrap();
    h.insert(
        header::COOKIE,
        issued.to_str()?.split(';').next().unwrap().parse()?,
    );
    let repeat = visit(&second, ITEM, &h).await;
    assert_eq!(landing.selected, repeat.selected);
    assert!(!repeat.measure && repeat.cookie.is_none());
    let bypass = visit(&locked, ITEM, &h).await;
    assert!(!bypass.selected && !bypass.measure && bypass.cookie.is_none());
    let retry = |result: &str, ms: i32| {
        let mut req = request(
            "/market-beta/item-ready",
            None,
            Some(json!({"result":result,"ms":ms})),
        );
        req.headers_mut()
            .insert("sec-fetch-site", "same-origin".parse().unwrap());
        req.headers_mut()
            .insert(header::COOKIE, h[header::COOKIE].clone());
        req
    };
    let mut foreign = retry("price", 5);
    foreign
        .headers_mut()
        .insert("sec-fetch-site", "same-site".parse()?);
    assert_eq!(app.clone().oneshot(foreign).await?.status(), 403);
    assert_eq!(app.clone().oneshot(retry("price", -1)).await?.status(), 400);
    assert_eq!(
        app.clone().oneshot(retry("invalid", 101)).await?.status(),
        400
    );
    assert_eq!(
        app.clone().oneshot(retry("price", 1234)).await?.status(),
        204
    );
    assert_eq!(
        app.clone().oneshot(retry("price", 9999)).await?.status(),
        204
    );
    let arms = store.arms().await?;
    assert_eq!(arms[0].unconfirmed, 0);
    assert_eq!(
        (
            arms[0].delivered,
            arms[0].observed,
            arms[0].median_origin_ms
        ),
        (1, 1, Some(36.))
    );
    assert_eq!(arms.len(), 1);
    assert_eq!(
        (
            arms[0].assigned,
            arms[0].reported,
            arms[0].ready,
            arms[0].median_ms
        ),
        (1, 1, 1, Some(1234.))
    );
    for replica in [&first, &second] {
        replica.0.buffer.record(
            "item",
            "classic",
            "complete",
            100,
            Duration::from_millis(10),
        );
        replica
            .0
            .buffer
            .record("item", "labs", "fallback", 0, Duration::ZERO);
        replica.flush().await;
    }
    let counts = store.counts().await?;
    let classic = counts.iter().find(|c| c.source == "classic").unwrap();
    assert_eq!(
        (classic.events, classic.bytes, classic.elapsed_us),
        (2, 200, 20000)
    );
    let dashboard = op
        .clone()
        .oneshot(request("/topcoat/api/state", Some(OPERATOR), None))
        .await?;
    let status: Value = serde_json::from_slice(&dashboard.into_body().collect().await?.to_bytes())?;
    assert_eq!(status["local_revision"], 1);
    assert_eq!(status["plan"]["rules"][0]["sizing"]["gain_tenths"], 50);
    assert_eq!(status["arms"][0]["assigned"], 1);
    assert!(!status.to_string().contains("subject"));
    assert_eq!(
        op.clone()
            .oneshot(edit(1, json!({"action":"stop_all"})))
            .await?
            .status(),
        204
    );
    second.refresh().await;
    assert!(!visit(&second, ITEM, &h).await.selected);
    assert_eq!(app.oneshot(retry("price", 999)).await?.status(), 404);
    assert_eq!(
        op.oneshot(edit(
            2,
            json!({"action":"start","tool":"item","mode":"aa","percent":100,"days":14})
        ))
        .await?
        .status(),
        204
    );
    second.refresh().await;
    let aa = visit(&second, ITEM, &h).await;
    assert!(!aa.selected && aa.measure && aa.cookie.is_some());
    assert_eq!(store.arms().await?.len(), 2);
    // An uncommitted operator change holds the plan row. A plain snapshot
    // read could still see revision 3 and incorrectly admit a new browser.
    let edit = db.begin().await?;
    edit.execute_unprepared("UPDATE topcoat_control SET revision = revision + 1")
        .await?;
    let blocked = timeout(
        Duration::from_secs(5),
        store.assign(3, "contended", &[0; 32], "control"),
    )
    .await?;
    edit.rollback().await?;
    assert!(
        blocked.is_err(),
        "The database must bound its own lock wait"
    );
    // A slow or ambiguous write must never issue a cookie or a script.
    let slow = test_controller(reviewed(), Plan::default(), store.clone());
    slow.refresh().await;
    assert_eq!(slow.current().unwrap().revision, 3);
    let lock = db.begin().await?;
    lock.execute_unprepared("LOCK TABLE topcoat_exposure IN ACCESS EXCLUSIVE MODE")
        .await?;
    let rejected = visit(&slow, ITEM, &browser()).await;
    assert!(!rejected.selected && !rejected.measure && rejected.cookie.is_none());
    lock.rollback().await?;
    // Wait behind the cancelled INSERT before checking the denominator.
    // A plain SELECT could race that statement after the blocking lock lifts.
    let barrier = db.begin().await?;
    barrier
        .execute_unprepared("LOCK TABLE topcoat_exposure IN ACCESS EXCLUSIVE MODE")
        .await?;
    barrier.rollback().await?;
    assert_eq!(
        store.arms().await?.iter().map(|a| a.assigned).sum::<i64>(),
        2
    );
    db.execute_unprepared("UPDATE topcoat_exposure SET assigned_at=assigned_at-interval '36 days'; UPDATE topcoat_hourly SET hour=hour-interval '36 days'").await?;
    store.prune().await?;
    assert!(store.arms().await?.is_empty());
    assert!(store.counts().await?.is_empty());
    Migrator::down(&db, Some(1)).await?;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    Ok(())
}
