//! Account list refreshes use the exact same authorized snapshot and
//! server-rendered forms as a document load. Socket data only invalidates
//! the view. It is never used as a source of permissions or HTML.
use super::*;
use crate::web::oauth::AuthDiscordUser;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::collections::BTreeSet;
use ultros_api_types::websocket::{ClientMessage, FilterPredicate, SocketMessageType};
use ultros_api_types::world_helper::AnySelector;

const ROOM: &str = "tc-list-room";
const SNAPSHOT: &str = "x-ultros-list";
const VERSION: &str = "x-ultros-list-version";

pub(crate) fn requested(path: &str, headers: &HeaderMap) -> bool {
    headers.get(SNAPSHOT).is_some_and(|v| v == "snapshot")
        && path
            .trim_end_matches('/')
            .strip_prefix("/list/")
            .and_then(|raw| raw.parse::<i32>().ok())
            .is_some_and(|id| id > 0)
}

pub(crate) fn same_viewer(user: Option<&UserData>, headers: &HeaderMap) -> bool {
    user.is_some_and(|u| matches_viewer(u.id, headers))
}

fn matches_viewer(id: u64, headers: &HeaderMap) -> bool {
    let mut values = headers.get_all("x-ultros-viewer").iter();
    matches!((values.next(),values.next()),(Some(viewer),None) if viewer==id.to_string().as_str())
}

// On pages with a list picker, a single authorized read covers the existing
// copies on this device. Requests contain IDs only, never local documents.
// Direct list views already have their version in the initial markup.
pub(crate) async fn versions(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    headers: HeaderMap,
    Json(ids): Json<Vec<i32>>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !matches_viewer(user.id, &headers) {
        return StatusCode::CONFLICT.into_response();
    }
    if ids.is_empty() || ids.len() > 64 || ids.iter().any(|id| *id <= 0) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(versions) = state.db.authorized_list_versions(ids, user.id as i64).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let result = versions
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(id, v)| (id, STANDARD.encode(v)))
        .collect::<BTreeMap<_, _>>();
    ([(header::CACHE_CONTROL, "private, no-store")], Json(result)).into_response()
}

// Listing ids are signed 64-bit values. Keep them as decimal strings on the
// wire so a browser never rounds two different physical stacks to one key.
fn exclusions(raw: &[String]) -> Option<BTreeSet<i64>> {
    if raw.len() > routes::MAX_REFERENCES {
        return None;
    }
    raw.iter().map(|v| v.parse::<i64>().ok()).collect()
}

/// Review another itinerary without changing the current one. All shopping
/// needs, prices and travel restrictions still come from the authorized list.
/// Only this tab's purchased and unavailable listing ids travel in the POST.
pub(crate) async fn review_trip(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    Path(id): Path<i32>,
    uri: Uri,
    headers: HeaderMap,
    Json(raw): Json<Vec<String>>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() || !matches_viewer(user.id, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(skip) = exclusions(&raw) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let worlds = &state.world_helper;
    let home = cookie(&headers, "HOME_WORLD").and_then(|name| {
        worlds
            .lookup_world_by_name(&name)?
            .as_world()
            .map(|w| w.name.as_str())
    });
    let q = Query::parse(&uri);
    let Some(trip) = Travel::read(
        worlds,
        home,
        q.get("travel"),
        q.get("excluded-worlds"),
        q.get("excluded-datacenters"),
    ) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok((authorized, stored)) = state
        .db
        .get_authorized_list_for_editor(id, user.id as i64)
        .await
    else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok((entry, items)) = crate::web::list_view(authorized) else {
        return StatusCode::CONFLICT.into_response();
    };
    let Some(scope) = worlds.lookup_selector(entry.list.wdr_filter) else {
        return StatusCode::CONFLICT.into_response();
    };
    let ids = trip.worlds(scope);
    let editable = entry.permission >= ListPermission::Write
        && !ultros_server_core::lists_readonly::lists_readonly();
    let Some(room) = Room::new(
        &entry,
        &items,
        stored.as_ref().map(|doc| doc.version.as_slice()),
        editable,
        "routes",
        &trip.live_markets(entry.list.wdr_filter, &ids),
    ) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let room = room.with_trip(&trip.suffix, home);
    if !room.matches(&headers) {
        return StatusCode::CONFLICT.into_response();
    }
    let Some(html) = routes::quote(&state, id, items, trip, ids, skip).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        html,
    )
        .into_response()
}

pub(crate) async fn fragment(frame: Option<Frame>) -> Response {
    let result = match frame
        .and_then(|frame| frame.page)
        .filter(|page| page.section_id == Some(ROOM))
    {
        None => StatusCode::CONFLICT.into_response(),
        Some(page) if page.content.is_empty() => StatusCode::NO_CONTENT.into_response(),
        Some(page) => {
            let mut html = format!("<div class=\"tc-primary\">{}</div>", page.content);
            if let Some(body) = page.deferred {
                html.push_str("<div class=\"tc-deferred\">");
                html.push_str(&body.await);
                html.push_str("</div>");
            }
            html.into_response()
        }
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (
                header::VARY,
                "Cookie, Accept-Language, X-Ultros-Viewer, X-Ultros-List, X-Ultros-List-Version, X-Ultros-Trip",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        result,
    )
        .into_response()
}

pub(super) struct Room {
    version: String,
    prices: String,
    doc: String,
    access: &'static str,
    editable: bool,
}

// Use one subscription even when several partial centers remain. A
// balanced expression keeps the JSON nesting shallow for wide markets.
fn market_filter(markets: &[AnySelector]) -> Option<FilterPredicate> {
    match markets {
        [] => None,
        [market] => Some(FilterPredicate::World(*market)),
        _ => {
            let (left, right) = markets.split_at(markets.len() / 2);
            Some(market_filter(left)?.or(market_filter(right)?))
        }
    }
}

impl Room {
    pub fn new(
        entry: &ListWithPermission,
        items: &[ListItem],
        version: Option<&[u8]>,
        editable: bool,
        mode: &str,
        markets: &[AnySelector],
    ) -> Option<Self> {
        // A subscription may have missed a commit between the first read
        // and its acknowledgement. On a matching initial stamp, skip all
        // graph resolution, listing reads and rendering. Later price and
        // activity invalidations must bypass this optimization.
        let mut bytes = serde_json::to_vec(&(entry, items, editable, mode)).ok()?;
        if let Some(version) = version {
            bytes.extend_from_slice(version);
        }
        let doc = version.map(|v| STANDARD.encode(v)).unwrap_or_default();
        let version = project::stamp(&bytes);
        let mut ids = items.iter().map(|item| item.item_id).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        let prices = if let Some(market) = market_filter(markets)
            .filter(|_| mode != "activity" && !ids.is_empty() && ids.len() <= 2048)
        {
            serde_json::to_string(&ClientMessage::AddSubscribe {
                subscription_id: Some(2),
                filter: if markets.len() > 1 {
                    FilterPredicate::Items(ids).and(market)
                } else {
                    market.and(FilterPredicate::Items(ids))
                },
                msg_type: SocketMessageType::Listings,
            })
            .ok()?
        } else {
            String::new()
        };
        Some(Self {
            version,
            prices,
            doc,
            access: access(entry),
            editable,
        })
    }

    // Both the control labels and the order of a whole-stack trip can
    // change with the home world, even without an explicit travel limit.
    pub fn with_trip(mut self, filters: &str, home: Option<&str>) -> Self {
        if !filters.is_empty() || home.is_some() {
            self.version = project::stamp(
                format!("{}|{}|{}", self.version, filters, home.unwrap_or_default()).as_bytes(),
            );
        }
        self
    }

    fn matches(&self, headers: &HeaderMap) -> bool {
        let mut versions = headers.get_all(VERSION).iter();
        matches!((versions.next(), versions.next()), (Some(version), None) if version == self.version.as_str())
    }

    pub fn unchanged(&self, site: &Site<'_>) -> Option<Page> {
        if !requested(site.path, site.headers) || !self.matches(site.headers) {
            return None;
        }
        let mut page = site.page(String::new(), String::new(), String::new());
        page.section_id = Some(ROOM);
        Some(page)
    }

    pub async fn wrap(&self, mut page: Page) -> Option<Page> {
        let mut header = markup! {
            <span id="tc-list-watch" hidden="hidden" data-version=(&self.version) data-prices=(&self.prices) data-doc=(&self.doc) data-access=(self.access) data-editable=(self.editable.to_string())></span>
        };
        header.push_str(&page.content);
        page.section_id = Some(ROOM);
        page.content = header.into();
        Some(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::list::List;

    #[test]
    fn trip_exclusions_preserve_large_listing_ids_and_reject_partial_input() {
        let first = 9_007_199_254_740_992_i64;
        assert_eq!(
            exclusions(&[
                first.to_string(),
                (first + 1).to_string(),
                first.to_string()
            ]),
            Some(BTreeSet::from([first, first + 1]))
        );
        assert_eq!(exclusions(&[]), Some(BTreeSet::new()));
        assert!(exclusions(&["123".into(), "no".into()]).is_none());
        assert!(exclusions(&vec!["1".into(); routes::MAX_REFERENCES + 1]).is_none());
    }

    #[test]
    fn subscriptions_follow_the_scope_and_stamp_authority() {
        let mut entry = ListWithPermission {
            list: List {
                id: 4,
                owner: 22,
                name: "Materials".into(),
                wdr_filter: AnySelector::World(63),
            },
            permission: ListPermission::Read,
            owner_name: None,
        };
        let item = |id| ListItem {
            id,
            item_id: 5057,
            list_id: 4,
            ..Default::default()
        };
        let items = vec![item(1), item(2)];
        let market = &[entry.list.wdr_filter];
        let before = Room::new(&entry, &items, Some(&[1]), false, "shop", market).unwrap();
        let mut headers = HeaderMap::new();
        assert!(!before.matches(&headers));
        headers.insert(VERSION, before.version.parse().unwrap());
        assert!(before.matches(&headers));
        headers.append(VERSION, before.version.parse().unwrap());
        assert!(!before.matches(&headers));
        assert!(!before.editable);
        assert_eq!(before.access, "Viewer");
        assert!(before.prices.contains("\"Items\":[5057]"));
        assert!(before.prices.contains("\"World\":63"));
        assert!(
            Room::new(&entry, &items, None, false, "activity", market)
                .unwrap()
                .prices
                .is_empty()
        );
        assert_ne!(
            before.version,
            Room::new(&entry, &items, Some(&[2]), false, "shop", market)
                .unwrap()
                .version
        );
        let limited = |home| {
            Room::new(&entry, &items, Some(&[1]), false, "shop", market)
                .unwrap()
                .with_trip("&travel=world", home)
                .version
        };
        assert_ne!(limited(Some("Cactuar")), limited(Some("Gilgamesh")));
        assert_ne!(limited(None), before.version);
        assert!(
            Room::new(&entry, &items, None, false, "shop", &[])
                .unwrap()
                .prices
                .is_empty()
        );
        entry.permission = ListPermission::Write;
        assert_ne!(
            before.version,
            Room::new(&entry, &items, Some(&[1]), false, "shop", market)
                .unwrap()
                .version
        );
    }

    #[test]
    fn refresh_is_only_for_an_account_list_and_one_viewer() {
        let mut headers = HeaderMap::new();
        headers.insert(SNAPSHOT, "snapshot".parse().unwrap());
        for path in [
            "/list",
            "/list/invite/3",
            "/list/device/4",
            "/list/0",
            "/list/-2",
            "/item/3",
        ] {
            assert!(!requested(path, &headers));
        }
        assert!(requested("/list/3", &headers));
        let user = UserData {
            id: 812741005137610002,
            username: "Tester".into(),
            avatar: String::new(),
        };
        assert!(!same_viewer(Some(&user), &headers));
        headers.append("x-ultros-viewer", user.id.to_string().parse().unwrap());
        assert!(same_viewer(Some(&user), &headers));
        assert!(!same_viewer(None, &headers));
        headers.append("x-ultros-viewer", "1".parse().unwrap());
        assert!(!same_viewer(Some(&user), &headers));
    }
}
