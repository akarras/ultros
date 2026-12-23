#[cfg(feature = "websocket")]
pub mod websocket;
#[cfg(feature = "websocket")]
pub use websocket::WebsocketClient;
extern crate core;

use crate::MarketView::{MultiView, SingleView};
use chrono::{DateTime, Local};
use reqwest::{Client, Method, Request, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_with::{TimestampMilliSeconds, TimestampSeconds, formats::Flexible, serde_as};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use thiserror::Error;
use tracing::info;

#[derive(Hash, Copy, Clone, Debug, Deserialize, Serialize, Eq, PartialEq, PartialOrd, Ord)]
pub struct ItemId(pub i32);

#[derive(Error, Debug)]
pub enum Error {
    #[error("URL parse error: {0}")]
    UrlParseError(#[from] url::ParseError),
    #[error("HTTP Error: {0}")]
    HttpError(#[from] reqwest::Error),
    #[error("JSON error: {0}")]
    JsonError(#[from] serde_json::Error),
    #[error("BSON error {0}")]
    BsonError(#[from] bson::error::Error),
    #[error("Websocket error {0}")]
    TungsteniteError(#[from] Box<async_tungstenite::tungstenite::Error>),
    #[error("Bad ID, listing returned id {0}")]
    BadId(u32),
    #[error("No items were suggested")]
    NoItems,
    /// Universalis answered with a non-success status. See [`check_status`] for why
    /// this exists rather than letting the body fall through to the deserializer.
    #[error("universalis returned HTTP {status} for {url}: {body}")]
    Status {
        status: u16,
        url: String,
        body: String,
    },
}

impl Error {
    /// True when Universalis answered `404 Not Found`.
    ///
    /// Every REST path in this client names an entity (a world, a datacenter, an
    /// item list), so a 404 means "Universalis does not know that entity" — a
    /// permanent condition callers should stop retrying, as opposed to the
    /// transient 429/5xx failures that are worth another pass.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::Status { status: 404, .. })
    }

    /// True when the request failed for a reason that is expected to clear on
    /// its own: Universalis rate-limiting us (`429`), a server-side failure or
    /// gateway timeout (`5xx` — their aggregated cache in particular sheds load
    /// with `502`/`504` under congestion), or the request never completing at
    /// all (connect/timeout).
    ///
    /// Callers use this to decide whether a failure is worth reporting. Ultros
    /// re-runs every catch-up path on a fixed cadence, so a transient failure
    /// costs one skipped cycle and nothing more; treating it as an application
    /// error just buries the real ones.
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Status { status, .. } => *status == 429 || (500..600).contains(status),
            Error::HttpError(e) => e.is_timeout() || e.is_connect() || e.is_request(),
            Error::TungsteniteError(e) => tungstenite_is_transient(e),
            _ => false,
        }
    }
}

/// The websocket half of [`Error::is_transient`]. The handshake is an HTTP
/// request through Cloudflare, so the same `429`/`5xx` rule applies to its
/// response (a `520` "origin returned an unknown error" is the usual one), and
/// a socket-level I/O failure is the websocket's connect/timeout.
fn tungstenite_is_transient(e: &async_tungstenite::tungstenite::Error) -> bool {
    use async_tungstenite::tungstenite::Error as WsError;
    match e {
        WsError::Http(response) => {
            let status = response.status().as_u16();
            status == 429 || (500..600).contains(&status)
        }
        WsError::Io(_) | WsError::ConnectionClosed | WsError::AlreadyClosed => true,
        _ => false,
    }
}

impl From<async_tungstenite::tungstenite::Error> for Error {
    fn from(value: async_tungstenite::tungstenite::Error) -> Self {
        Self::TungsteniteError(Box::new(value))
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MateriaView {
    #[serde(rename = "slotID")]
    pub slot_id: Option<u32>,
    #[serde(rename = "materiaID")]
    pub materia_id: u32,
}

pub type StackSizeHistogram = HashMap<u64, u16>;

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ListingMultiViewData {
    #[serde(rename = "itemID")]
    pub item_id: u32,
    pub last_upload_time: i64,
    pub listings: Vec<ListingView>,
    pub recent_history: Vec<SaleView>,
    pub current_average_price: f64,
    #[serde(rename = "currentAveragePriceNQ")]
    pub current_average_price_nq: f64,
    #[serde(rename = "currentAveragePriceHQ")]
    pub current_average_price_hq: f64,
    pub regular_sale_velocity: f64,
    pub nq_sale_velocity: f64,
    pub hq_sale_velocity: f64,
    pub average_price: f64,
    #[serde(rename = "averagePriceNQ")]
    pub average_price_nq: f64,
    #[serde(rename = "averagePriceHQ")]
    pub average_price_hq: f64,
    pub min_price: f64,
    #[serde(rename = "minPriceNQ")]
    pub min_price_nq: f64,
    #[serde(rename = "minPriceHQ")]
    pub min_price_hq: f64,
    pub max_price: f64,
    #[serde(rename = "maxPriceNQ")]
    pub max_price_nq: f64,
    #[serde(rename = "maxPriceHQ")]
    pub max_price_hq: f64,
    pub stack_size_histogram: StackSizeHistogram,
    #[serde(rename = "stackSizeHistogramNQ")]
    pub stack_size_histogram_nq: StackSizeHistogram,
    #[serde(rename = "stackSizeHistogramHQ")]
    pub stack_size_histogram_hq: StackSizeHistogram,
    pub world_upload_times: Option<Value>,
}

#[serde_as]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ListingView {
    #[serde_as(as = "TimestampSeconds<i64, Flexible>")]
    pub last_review_time: DateTime<Local>,
    pub price_per_unit: Option<u32>,
    pub quantity: Option<u32>,
    #[serde(rename = "stainID")]
    pub stain_id: Option<u32>,
    pub world_name: Option<String>,
    #[serde(rename = "worldID")]
    pub world_id: Option<u16>,
    pub creator_name: Option<String>,
    /// UUID
    #[serde(rename = "creatorID")]
    pub creator_id: Option<String>,
    pub hq: bool,
    pub is_crafted: bool,
    /// Universalis' stable identity for a listing (a decimal string too large
    /// for u32). Sent as `listingID` — the previous `listing_id: Option<u32>`
    /// under `rename_all = "camelCase"` looked for `listingId` and silently
    /// deserialized to `None` on every REST and websocket payload.
    #[serde(rename = "listingID")]
    pub listing_id: Option<String>,
    pub materia: Vec<MateriaView>,
    pub on_mannequin: bool,
    pub retainer_city: u32,
    /// UUID
    #[serde(rename = "retainerID")]
    pub retainer_id: Option<String>,
    pub retainer_name: String,
    #[serde(rename = "sellerID")]
    pub seller_id: Option<String>,
    pub total: u32,
    pub tax: i32,
}

#[serde_as]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SaleView {
    pub hq: bool,
    pub price_per_unit: i32,
    pub quantity: i32,
    #[serde_as(as = "TimestampSeconds<i64, Flexible>")]
    pub timestamp: DateTime<Local>,
    pub on_mannequin: bool,
    pub world_name: Option<String>,
    #[serde(rename = "worldID")]
    pub world_id: Option<WorldId>,
    pub buyer_name: String,
    pub total: i32,
}

/// Response of `/api/v2/aggregated/{world}/{ids}` — Universalis' cached
/// per-item market summary (served straight from their Redis, so it reflects
/// the same state their listing boards are built from). Only the fields the
/// drift probe needs are modeled; the endpoint also carries recent-purchase,
/// average-price and sale-velocity blocks that are ignored here.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedView {
    #[serde(default)]
    pub results: Vec<AggregatedItemView>,
    /// Item ids Universalis could not answer for (unknown/unmarketable items).
    #[serde(default)]
    pub failed_items: Vec<i32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedItemView {
    pub item_id: i32,
    #[serde(default)]
    pub nq: AggregatedQualityView,
    #[serde(default)]
    pub hq: AggregatedQualityView,
}

/// A quality (NQ or HQ) block. When an item has no listings of that quality
/// the block is present but empty (`"hq": {"minListing": {}}`), hence the
/// defaults all the way down.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedQualityView {
    #[serde(default)]
    pub min_listing: AggregatedScopesView,
}

/// Scope breakdown of an aggregated statistic. Requests scoped to a world get
/// a `world` entry only when that world has data; `dc`/`region` are ignored.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedScopesView {
    #[serde(default)]
    pub world: Option<AggregatedPriceView>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedPriceView {
    pub price: i64,
}

impl AggregatedItemView {
    /// Cheapest listed price on the queried world as (nq, hq), `None` where
    /// that quality has no listings.
    pub fn world_min_prices(&self) -> (Option<i64>, Option<i64>) {
        (
            self.nq.min_listing.world.as_ref().map(|p| p.price),
            self.hq.min_listing.world.as_ref().map(|p| p.price),
        )
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(untagged)]
pub enum MarketView {
    SingleView(CurrentlyShownSingleView),
    MultiView(CurrentlyShownMultiView),
}

impl MarketView {
    pub fn get_listings_for_item_id(&self, id: u32) -> Result<&Vec<ListingView>, Error> {
        match self {
            SingleView(v) => {
                if v.item_id != id {
                    return Err(Error::BadId(v.item_id));
                }

                Ok(&v.listings)
            }
            MultiView(v) => v
                .items
                .get(&id)
                .ok_or(Error::BadId(id))
                .map(|m| &m.listings),
        }
    }

    pub fn items(self) -> impl Iterator<Item = (ItemId, Vec<ListingView>, Vec<SaleView>)> {
        match self {
            SingleView(single) => vec![(
                ItemId(single.item_id as i32),
                single.listings,
                single.recent_history,
            )]
            .into_iter(),
            MultiView(multi) => multi
                .items
                .into_iter()
                .map(|(i, d)| (ItemId(i as i32), d.listings, d.recent_history))
                .collect::<Vec<_>>()
                .into_iter(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CurrentlyShownSingleView {
    #[serde(rename = "itemID")]
    pub item_id: u32,
    pub listings: Vec<ListingView>,
    pub recent_history: Vec<SaleView>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CurrentlyShownMultiView {
    #[serde(rename = "itemIDs")]
    pub item_ids: Vec<u32>,
    pub items: HashMap<u32, ListingMultiViewData>,
    pub unresolved_items: Vec<Value>,
    pub dc_name: Option<String>,
}

#[derive(Clone)]
pub struct UniversalisClient {
    client: Client,
    api_url: String,
}

const PUBLIC_URL: &str = "https://universalis.app";

/// Origin of the market feed. `UNIVERSALIS_URL` replaces it with a stand-in,
/// such as `http://127.0.0.1:9000`, so a whole-site test can control exactly
/// which sales and listings arrive. Leave it unset everywhere else.
fn origin(configured: Option<String>) -> String {
    match configured.as_deref().map(str::trim) {
        None | Some("") => PUBLIC_URL.to_owned(),
        Some(url) => {
            tracing::warn!(url, "UNIVERSALIS_URL replaces the public market feed");
            url.trim_end_matches('/').to_owned()
        }
    }
}

fn api_url(origin: &str) -> String {
    format!("{origin}/api/v2")
}

/// The socket shares the REST origin, with `http` swapped for `ws`.
#[cfg(feature = "websocket")]
fn socket_url(origin: &str) -> String {
    let origin = origin
        .strip_prefix("http")
        .map_or_else(|| origin.to_owned(), |rest| format!("ws{rest}"));
    format!("{origin}/api/ws")
}

fn configured_origin() -> String {
    origin(std::env::var("UNIVERSALIS_URL").ok())
}

#[derive(Serialize, Deserialize, Debug, Copy, Clone, Eq, PartialEq, PartialOrd, Ord, Hash)]
pub struct WorldId(pub i32);

#[derive(Serialize, Deserialize, Debug, Clone, Eq, PartialEq, PartialOrd, Ord, Hash)]
pub struct RegionName(pub String);

#[derive(Serialize, Deserialize, Debug, Clone, Eq, PartialEq, PartialOrd, Ord, Hash)]
pub struct DataCenterName(pub String);

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DataCentersView(pub Vec<DataCenterView>);

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DataCenterView {
    pub name: DataCenterName,
    pub region: RegionName,
    pub worlds: Vec<WorldId>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WorldsView(pub Vec<WorldView>);

#[derive(Serialize, Deserialize, Debug, Clone, Eq, PartialEq, PartialOrd, Ord, Hash)]
pub struct WorldName(pub String);

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WorldView {
    pub id: WorldId,
    pub name: WorldName,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum HistoryView {
    SingleView(Box<HistorySingleView>),
    MultiView(Box<HistoryMultiView>),
}

#[serde_as]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub hq: bool,
    pub price_per_unit: u64,
    pub quantity: u32,
    pub buyer_name: Option<String>,
    pub on_mannequin: Option<bool>,
    #[serde_as(as = "TimestampSeconds<i64, Flexible>")]
    pub timestamp: DateTime<Local>,
    pub world_name: Option<WorldName>,
    #[serde(rename = "worldID")]
    pub world_id: Option<WorldId>,
}

#[serde_as]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HistoryMultiView {
    #[serde(rename = "itemIDs")]
    pub item_ids: Vec<u32>,
    pub items: BTreeMap<u32, HistorySingleView>,
    pub dc_name: Option<String>,
    pub unresolved_items: Vec<u32>,
}

#[serde_as]
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HistorySingleView {
    #[serde(rename = "itemID")]
    pub item_id: u32,
    pub entries: Vec<HistoryEntry>,
    #[serde_as(as = "TimestampMilliSeconds<i64, Flexible>")]
    pub last_upload_time: DateTime<Local>,
    pub dc_name: Option<String>,
    pub stack_size_histogram: StackSizeHistogram,
    #[serde(rename = "stackSizeHistogramHQ")]
    pub stack_size_histogram_hq: StackSizeHistogram,
    #[serde(rename = "stackSizeHistogramNQ")]
    pub stack_size_histogram_nq: StackSizeHistogram,
    pub nq_sale_velocity: f64,
    pub hq_sale_velocity: f64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct MostRecentlyUpdatedItemsView {
    pub items: Vec<WorldItemRecencyView>,
}

#[serde_as]
#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorldItemRecencyView {
    // The item ID.
    #[serde(rename = "itemID")]
    pub item_id: i32,
    // The last upload time for the item on the listed world.
    #[serde_as(as = "TimestampMilliSeconds<i64, Flexible>")]
    pub last_upload_time: DateTime<Local>,
    // The world ID.
    #[serde(rename = "worldID")]
    pub world_id: i32,
    // The world name.
    pub world_name: Option<String>,
}

pub enum WorldOrDatacenter<'a> {
    World(&'a str),
    Datacenter(&'a str),
}

/// How much of an error body to keep in [`Error::Status`]. Universalis' problem
/// documents are ~160 bytes; the cap only matters if it ever returns an HTML
/// error page from a proxy.
const ERROR_BODY_SNIPPET_LEN: usize = 300;

/// Reject non-success responses before anything tries to deserialize the body.
///
/// Universalis answers errors with an RFC 9457 problem document
/// (`{"type":…,"title":"Not Found","status":404,"traceId":…}`), which has none of
/// the fields of the success payloads. Calling `Response::json()` straight off the
/// response therefore reports `missing field \`items\`` — a message that reads like
/// upstream schema drift and completely hides the status. That is exactly what
/// ultros' catch-up sweep logged for every world Universalis has since dropped.
fn check_status(status: u16, url: &str, body: &[u8]) -> Result<(), Error> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let body = String::from_utf8_lossy(body);
    let snippet = match body.char_indices().nth(ERROR_BODY_SNIPPET_LEN) {
        Some((idx, _)) => format!("{}…", &body[..idx]),
        None => body.into_owned(),
    };
    Err(Error::Status {
        status,
        url: url.to_string(),
        body: snippet,
    })
}

/// Read a response body, mapping a non-success status to [`Error::Status`].
async fn checked_body(url: &str, response: reqwest::Response) -> Result<Vec<u8>, Error> {
    let status = response.status().as_u16();
    let body = response.bytes().await?.to_vec();
    check_status(status, url, &body)?;
    Ok(body)
}

/// [`checked_body`] plus deserialization, for the endpoints with a single response shape.
async fn checked_json<T: serde::de::DeserializeOwned>(
    url: &str,
    response: reqwest::Response,
) -> Result<T, Error> {
    let body = checked_body(url, response).await?;
    Ok(serde_json::from_slice(&body)?)
}

/// Label value for `ultros_universalis_requests_total{status}`: the HTTP
/// status Universalis answered with, or `transport` when no response came
/// back at all (connect failure, timeout, TLS).
fn status_label(result: &Result<reqwest::Response, reqwest::Error>) -> String {
    match result {
        Ok(response) => response.status().as_u16().to_string(),
        Err(_) => "transport".to_string(),
    }
}

impl UniversalisClient {
    pub fn new(user_agent: impl ToString) -> Self {
        Self::with_request_timeout(user_agent, Duration::from_secs(30))
    }

    fn with_request_timeout(user_agent: impl ToString, timeout: Duration) -> Self {
        let client = Client::builder()
            .user_agent(user_agent.to_string())
            .connect_timeout(timeout.min(Duration::from_secs(5)))
            .read_timeout(timeout.min(Duration::from_secs(15)))
            .timeout(timeout)
            .build()
            .unwrap();

        UniversalisClient {
            client,
            api_url: api_url(&configured_origin()),
        }
    }

    /// Every REST call goes through here so outbound traffic to Universalis is
    /// counted once, per endpoint, regardless of which caller made it:
    /// `ultros_universalis_requests_total{endpoint,status}` and
    /// `ultros_universalis_request_duration_seconds{endpoint}`. `endpoint` is
    /// the route family (`current`, `aggregated`, ...), never the URL, so the
    /// cardinality stays at a handful of series.
    async fn send(&self, endpoint: &'static str, url: &str) -> Result<reqwest::Response, Error> {
        let request = Request::new(Method::GET, Url::parse(url)?);
        let started = std::time::Instant::now();
        let result = self.client.execute(request).await;
        let status = status_label(&result);
        metrics::counter!(
            "ultros_universalis_requests_total",
            "endpoint" => endpoint,
            "status" => status
        )
        .increment(1);
        metrics::histogram!(
            "ultros_universalis_request_duration_seconds",
            "endpoint" => endpoint
        )
        .record(started.elapsed().as_secs_f64());
        Ok(result?)
    }

    pub async fn get_data_centers(&self) -> Result<DataCentersView, Error> {
        let url = format!("{}/data-centers", self.api_url);
        let response = self.send("data_centers", &url).await?;
        checked_json(&url, response).await
    }

    pub async fn get_worlds(&self) -> Result<WorldsView, Error> {
        let url = format!("{}/worlds", self.api_url);
        let response = self.send("worlds", &url).await?;
        checked_json(&url, response).await
    }

    pub async fn marketboard_current_data(
        &self,
        world_or_datacenter: &str,
        item_ids: &[i32],
    ) -> Result<MarketView, Error> {
        if item_ids.is_empty() {
            return Err(Error::NoItems);
        }
        let id_str = Self::ids_to_string(item_ids);
        let url = format!("{}/{world_or_datacenter}/{id_str}", self.api_url);
        info!("Getting current marketboard data: {url}");
        let response = self.send("current", &url).await?;
        let body = checked_body(&url, response).await?;
        // serde struggles with this untagged enum so I just manually decide for it :)
        Ok(if item_ids.len() == 1 {
            SingleView(serde_json::from_slice(&body)?)
        } else {
            MultiView(serde_json::from_slice(&body)?)
        })
    }

    /// `/aggregated/{world_or_datacenter}/{ids}` — cached per-item min prices
    /// and market stats. Far cheaper for Universalis to serve than the full
    /// board endpoint (pure cache read), so it is the right primitive for
    /// checking whether our stored boards have drifted from theirs. At most
    /// 100 ids per request, like the other item-list endpoints.
    pub async fn aggregated_market_data(
        &self,
        world_or_datacenter: &str,
        item_ids: &[i32],
    ) -> Result<AggregatedView, Error> {
        if item_ids.is_empty() {
            return Err(Error::NoItems);
        }
        let id_str = Self::ids_to_string(item_ids);
        let url = format!("{}/aggregated/{world_or_datacenter}/{id_str}", self.api_url);
        info!("Getting aggregated marketboard data: {url}");
        let response = self.send("aggregated", &url).await?;
        checked_json(&url, response).await
    }

    pub async fn get_item_history(
        &self,
        world_or_datacenter: &str,
        item_ids: &[i32],
    ) -> Result<HistoryView, Error> {
        let id_str = Self::ids_to_string(item_ids);
        let url = format!(
            "{}/history/{world_or_datacenter}/{}?entries=4800",
            self.api_url, id_str
        );
        info!("getting historical marketboard data: {url}");
        let response = self.send("history", &url).await?;
        let body = checked_body(&url, response).await?;
        Ok(if item_ids.len() == 1 {
            HistoryView::SingleView(serde_json::from_slice(&body)?)
        } else {
            HistoryView::MultiView(serde_json::from_slice(&body)?)
        })
    }

    pub async fn recently_updated_items(
        &self,
        filter: WorldOrDatacenter<'_>,
        entries: u8,
    ) -> Result<MostRecentlyUpdatedItemsView, Error> {
        let world_filter_str = match filter {
            WorldOrDatacenter::World(world) => format!("world={world}"),
            WorldOrDatacenter::Datacenter(datacenter) => format!("datacenter={datacenter}"),
        };
        let url = format!(
            "{}/extra/stats/most-recently-updated?entries={entries}&{world_filter_str}",
            self.api_url
        );
        info!("getting recently updated items {url}");
        let response = self.send("recently_updated", &url).await?;
        checked_json(&url, response).await
    }

    fn ids_to_string(item_ids: &[i32]) -> String {
        let id_strs: Vec<_> = item_ids.iter().map(|m| m.to_string()).collect();
        id_strs.join(",")
    }
}

#[cfg(test)]
mod aggregated_test {
    use crate::AggregatedView;

    /// Trimmed from a live `/api/v2/aggregated/Jenova/13708,4650,99999999`
    /// response (2026-08-27): item 13708 has NQ listings only (empty `hq`
    /// block), 4650 has both qualities, and the unknown id lands in
    /// `failedItems`. The unmodeled blocks (recentPurchase etc.) stay in the
    /// body to prove they are tolerated.
    const BODY: &str = r#"{
      "results": [
        {
          "itemId": 13708,
          "nq": {
            "minListing": {
              "world": {"price": 33997},
              "dc": {"price": 33997, "worldId": 40},
              "region": {"price": 22222, "worldId": 78}
            },
            "recentPurchase": {"world": {"price": 33999, "timestamp": 1787889646000}},
            "averageSalePrice": {"world": {"price": 30790.766169154227}},
            "dailySaleVelocity": {"world": {"quantity": 62.58118970983941}}
          },
          "hq": {"minListing": {}, "recentPurchase": {}, "averageSalePrice": {}, "dailySaleVelocity": {}},
          "worldUploadTimes": [{"worldId": 40, "timestamp": 1787892994191}]
        },
        {
          "itemId": 4650,
          "nq": {"minListing": {"world": {"price": 138}}},
          "hq": {"minListing": {"world": {"price": 690420}}}
        }
      ],
      "failedItems": [99999999]
    }"#;

    #[test]
    fn parses_live_shape_and_reads_world_min_prices() {
        let view: AggregatedView = serde_json::from_str(BODY).unwrap();
        assert_eq!(view.failed_items, [99999999]);
        assert_eq!(view.results.len(), 2);
        assert_eq!(view.results[0].item_id, 13708);
        assert_eq!(view.results[0].world_min_prices(), (Some(33997), None));
        assert_eq!(
            view.results[1].world_min_prices(),
            (Some(138), Some(690420))
        );
    }

    /// A world request for an item with no listings at all still returns the
    /// item, with both quality blocks empty.
    #[test]
    fn empty_market_is_none_none() {
        let body = r#"{"results": [{"itemId": 7, "nq": {"minListing": {}}, "hq": {"minListing": {}}}], "failedItems": []}"#;
        let view: AggregatedView = serde_json::from_str(body).unwrap();
        assert_eq!(view.results[0].world_min_prices(), (None, None));
    }
}

#[cfg(test)]
mod status_test {
    use crate::{Error, MostRecentlyUpdatedItemsView, check_status, status_label};

    /// Verbatim body Universalis returns for a world it does not know, e.g.
    /// `/extra/stats/most-recently-updated?entries=200&world=Innocence`.
    const NOT_FOUND_BODY: &[u8] = br#"{"type":"https://tools.ietf.org/html/rfc9110#section-15.5.5","title":"Not Found","status":404,"traceId":"00-1046d7d509da111cf20beb46d99f08dc-5aaf766c058a47f2-01"}"#;

    const URL: &str = "https://universalis.app/api/v2/extra/stats/most-recently-updated?entries=200&world=Innocence";

    /// The `status` label is the numeric HTTP status when Universalis answered
    /// at all (a 429 or 503 is still an answer) and `transport` only when the
    /// request never produced a response.
    #[test]
    fn status_label_reports_status_or_transport() {
        for status in [200u16, 404, 429, 503] {
            let response: reqwest::Response = http::Response::builder()
                .status(status)
                .body("")
                .unwrap()
                .into();
            assert_eq!(status_label(&Ok(response)), status.to_string());
        }
        let err = reqwest::Client::new()
            .get("not a url")
            .build()
            .expect_err("an invalid URL never builds a request");
        assert_eq!(status_label(&Err(err)), "transport");
    }

    #[test]
    fn not_found_is_reported_as_a_status_error_not_a_schema_error() {
        let err = check_status(404, URL, NOT_FOUND_BODY).unwrap_err();
        let rendered = err.to_string();
        assert!(rendered.contains("404"), "{rendered}");
        assert!(rendered.contains("world=Innocence"), "{rendered}");
        // The old code deserialized this body as the success type and reported
        // the resulting serde complaint instead of the status.
        assert!(!rendered.contains("missing field"), "{rendered}");
    }

    #[test]
    fn not_found_is_distinguishable_from_transient_failures() {
        assert!(
            check_status(404, URL, NOT_FOUND_BODY)
                .unwrap_err()
                .is_not_found()
        );
        assert!(
            !check_status(429, URL, b"slow down")
                .unwrap_err()
                .is_not_found()
        );
        assert!(
            !check_status(503, URL, b"upstream down")
                .unwrap_err()
                .is_not_found()
        );
    }

    /// The aggregated endpoint sheds load with `504` under congestion (issue
    /// GlitchTip-7283: 115 reports in five hours, all upstream gateway
    /// timeouts). Those must classify as transient so the caller can log
    /// rather than report them.
    #[test]
    fn transient_statuses_are_recognized() {
        for status in [429, 500, 502, 503, 504] {
            let err = check_status(status, URL, b"upstream sad").unwrap_err();
            assert!(err.is_transient(), "{status} should be transient: {err}");
            assert!(!err.is_not_found(), "{status} is not a 404: {err}");
        }
    }

    /// A permanent answer — the entity does not exist, or the body did not
    /// parse — is not something another pass will fix.
    #[test]
    fn permanent_failures_are_not_transient() {
        for status in [400, 404, 410, 422] {
            let err = check_status(status, URL, NOT_FOUND_BODY).unwrap_err();
            assert!(!err.is_transient(), "{status} should be permanent: {err}");
        }
        let schema_err: Error = serde_json::from_str::<MostRecentlyUpdatedItemsView>("{}")
            .unwrap_err()
            .into();
        assert!(!schema_err.is_transient(), "{schema_err}");
        assert!(!schema_err.is_not_found(), "{schema_err}");
    }

    /// The websocket handshake goes through Cloudflare, which answers `520`
    /// when Universalis' origin hiccups (GlitchTip-8052). The reconnect loop
    /// retries every couple of seconds, so that must not be reported.
    #[test]
    fn websocket_handshake_5xx_is_transient() {
        use async_tungstenite::tungstenite::{self, http};
        let handshake = |status: u16| -> Error {
            let response = http::Response::builder()
                .status(status)
                .body(Some(
                    b"error code: 520
"
                    .to_vec(),
                ))
                .unwrap();
            tungstenite::Error::Http(Box::new(response)).into()
        };
        for status in [429, 502, 520, 530] {
            assert!(
                handshake(status).is_transient(),
                "{status} should be transient"
            );
        }
        for status in [400, 401, 403, 404] {
            assert!(
                !handshake(status).is_transient(),
                "{status} should be permanent"
            );
        }
        let io: Error =
            tungstenite::Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
                .into();
        assert!(io.is_transient(), "{io}");
        let url: Error = tungstenite::Error::Url(tungstenite::error::UrlError::NoHostName).into();
        assert!(!url.is_transient(), "{url}");
    }

    #[test]
    fn success_statuses_pass_through() {
        assert!(check_status(200, URL, b"{}").is_ok());
        assert!(check_status(204, URL, b"").is_ok());
    }

    #[test]
    fn error_bodies_are_truncated_but_still_identify_the_status() {
        let huge = vec![b'x'; 10_000];
        let err = check_status(500, URL, &huge).unwrap_err();
        match &err {
            Error::Status { body, status, .. } => {
                assert_eq!(*status, 500);
                assert!(body.ends_with('…'), "{body}");
                assert!(body.len() < 400, "body was {} bytes", body.len());
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn truncation_does_not_split_a_utf8_character() {
        // A multi-byte body longer than the cap must not panic on a byte slice.
        let body = "é".repeat(1_000).into_bytes();
        let err = check_status(500, URL, &body).unwrap_err();
        assert!(err.to_string().contains("500"));
    }

    #[test]
    fn a_success_body_still_parses_after_the_status_check() {
        let body = br#"{"items":[{"itemID":5,"lastUploadTime":1786194855389,"worldID":63,"worldName":"Gilgamesh"}]}"#;
        check_status(200, URL, body).unwrap();
        let parsed: MostRecentlyUpdatedItemsView = serde_json::from_slice(body).unwrap();
        assert_eq!(parsed.items.len(), 1);
    }
}

#[cfg(test)]
mod test {
    use crate::{CurrentlyShownMultiView, MarketView, UniversalisClient};

    async fn assert_stalled_rest_request_times_out(send_headers: bool) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            if send_headers {
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n[")
                    .await
                    .unwrap();
            }
            std::future::pending::<()>().await;
        });
        let client = UniversalisClient::with_request_timeout(
            "ultros-test",
            std::time::Duration::from_millis(500),
        );
        let request = async {
            let response = client.send("test", &url).await?;
            crate::checked_json::<serde_json::Value>(&url, response).await
        };
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), request).await;
        server.abort();
        let error = result
            .expect("a stalled upstream must be bounded")
            .unwrap_err();
        assert!(matches!(&error, crate::Error::HttpError(error) if error.is_timeout()));
        assert!(
            error.is_transient(),
            "timeouts remain eligible for catch-up retries"
        );
    }

    #[tokio::test]
    async fn stalled_response_headers_are_bounded() {
        assert_stalled_rest_request_times_out(false).await;
    }

    #[tokio::test]
    async fn stalled_response_bodies_are_bounded() {
        assert_stalled_rest_request_times_out(true).await;
    }

    #[tokio::test]
    async fn test_get_worlds() {
        let client = UniversalisClient::new("ultros");
        client.get_worlds().await.unwrap();
        client.get_data_centers().await.unwrap();
    }

    #[tokio::test]
    async fn test_marketboard_multiview_parse() {
        let data: CurrentlyShownMultiView =
            reqwest::get("https://universalis.app/api/v2/Aether/15858,30862")
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
        assert!(!data.items.is_empty());
    }

    #[tokio::test]
    async fn test_marketboard() {
        let client = UniversalisClient::new("ultros");
        let items = client
            .marketboard_current_data("Aether", &[24144])
            .await
            .unwrap();
        match items {
            MarketView::SingleView(s) => assert!(s.listings.len() > 1),
            MarketView::MultiView(_) => panic!("unexpected"),
        }

        let multiview = client
            .marketboard_current_data("Aether", &[15858, 30862])
            .await
            .unwrap();
        match multiview {
            MarketView::SingleView(_) => panic!("unexpected"),
            MarketView::MultiView(v) => {
                assert!(!v.items.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn test_history() {
        let client = UniversalisClient::new("ultros");

        // let data : HistorySingleView = serde_json::from_str(&test_data).unwrap();
        client.get_item_history("Aether", &[15858]).await.unwrap();
        client.get_item_history("Aether", &[3, 2]).await.unwrap();
    }

    #[tokio::test]
    async fn test_local_world_history() {
        let client = UniversalisClient::new("ultros");
        client
            .get_item_history("Sargatanas", &[36693])
            .await
            .unwrap();
        client
            .get_item_history("Sargatanas", &[36693, 2])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_recently_updated() {
        let client = UniversalisClient::new("ultros");
        let entries = client
            .recently_updated_items(crate::WorldOrDatacenter::World("Sargatanas"), 200)
            .await
            .unwrap();
        assert_eq!(entries.items.len(), 200);
    }
}

#[cfg(test)]
mod pure_tests {
    //! Network-independent unit tests.

    use super::*;

    fn empty_listing() -> ListingView {
        ListingView {
            last_review_time: DateTime::<Local>::from(
                DateTime::parse_from_rfc3339("2024-01-01T00:00:00+00:00").unwrap(),
            ),
            price_per_unit: Some(100),
            quantity: Some(1),
            stain_id: None,
            world_name: None,
            world_id: None,
            creator_name: None,
            creator_id: None,
            hq: false,
            is_crafted: false,
            listing_id: None,
            materia: vec![],
            on_mannequin: false,
            retainer_city: 1,
            retainer_id: None,
            retainer_name: "Bob".into(),
            seller_id: None,
            total: 100,
            tax: 0,
        }
    }

    /// The exact field shape Universalis sends on both REST and websocket:
    /// `listingID` (capital D) carrying a decimal string too large for u32.
    /// Regression: the old `Option<u32>` field under `rename_all = "camelCase"`
    /// looked for `listingId`, so every payload deserialized to `None` and the
    /// listing's stable identity was silently discarded.
    #[test]
    fn listing_view_parses_listing_id_from_the_wire_shape() {
        let json = r#"{
            "lastReviewTime": 1786225863,
            "pricePerUnit": 1499999,
            "quantity": 1,
            "stainID": 0,
            "creatorName": "",
            "creatorID": null,
            "hq": false,
            "isCrafted": false,
            "listingID": "21392098345024855",
            "materia": [{"slotID": 0, "materiaID": 41}],
            "onMannequin": false,
            "retainerCity": 1,
            "retainerID": "33777097243838095",
            "retainerName": "Stinky'ra",
            "sellerID": null,
            "total": 1499999,
            "tax": 74999
        }"#;
        let listing: ListingView = serde_json::from_str(json).unwrap();
        assert_eq!(listing.listing_id.as_deref(), Some("21392098345024855"));
        assert_eq!(listing.materia[0].materia_id, 41);
        assert_eq!(listing.stain_id, Some(0));
    }

    #[test]
    fn ids_to_string_joins_with_commas() {
        assert_eq!(UniversalisClient::ids_to_string(&[1, 2, 3]), "1,2,3");
        assert_eq!(UniversalisClient::ids_to_string(&[42]), "42");
        assert_eq!(UniversalisClient::ids_to_string(&[]), "");
    }

    #[test]
    fn single_view_returns_listings_for_matching_id() {
        let view = MarketView::SingleView(CurrentlyShownSingleView {
            item_id: 7,
            listings: vec![empty_listing()],
            recent_history: vec![],
        });
        let listings = view.get_listings_for_item_id(7).unwrap();
        assert_eq!(listings.len(), 1);
    }

    #[test]
    fn single_view_returns_bad_id_for_non_matching_id() {
        let view = MarketView::SingleView(CurrentlyShownSingleView {
            item_id: 7,
            listings: vec![empty_listing()],
            recent_history: vec![],
        });
        let err = view.get_listings_for_item_id(9).unwrap_err();
        assert!(matches!(err, Error::BadId(7)));
    }

    #[test]
    fn multi_view_returns_listings_for_present_id() {
        let mut items = HashMap::new();
        items.insert(
            42,
            ListingMultiViewData {
                item_id: 42,
                last_upload_time: 0,
                listings: vec![empty_listing()],
                recent_history: vec![],
                current_average_price: 0.0,
                current_average_price_nq: 0.0,
                current_average_price_hq: 0.0,
                regular_sale_velocity: 0.0,
                nq_sale_velocity: 0.0,
                hq_sale_velocity: 0.0,
                average_price: 0.0,
                average_price_nq: 0.0,
                average_price_hq: 0.0,
                min_price: 0.0,
                min_price_nq: 0.0,
                min_price_hq: 0.0,
                max_price: 0.0,
                max_price_nq: 0.0,
                max_price_hq: 0.0,
                stack_size_histogram: HashMap::new(),
                stack_size_histogram_nq: HashMap::new(),
                stack_size_histogram_hq: HashMap::new(),
                world_upload_times: None,
            },
        );
        let view = MarketView::MultiView(CurrentlyShownMultiView {
            item_ids: vec![42],
            items,
            unresolved_items: vec![],
            dc_name: None,
        });
        assert_eq!(view.get_listings_for_item_id(42).unwrap().len(), 1);
    }

    #[test]
    fn multi_view_returns_bad_id_for_missing_id() {
        let view = MarketView::MultiView(CurrentlyShownMultiView {
            item_ids: vec![],
            items: HashMap::new(),
            unresolved_items: vec![],
            dc_name: None,
        });
        assert!(matches!(
            view.get_listings_for_item_id(99).unwrap_err(),
            Error::BadId(99)
        ));
    }

    #[test]
    fn single_view_items_yields_single_tuple() {
        let view = MarketView::SingleView(CurrentlyShownSingleView {
            item_id: 5,
            listings: vec![empty_listing()],
            recent_history: vec![],
        });
        let items: Vec<_> = view.items().collect();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, ItemId(5));
        assert_eq!(items[0].1.len(), 1);
    }

    #[test]
    fn multi_view_items_yields_one_tuple_per_item() {
        let mut items_map = HashMap::new();
        for id in [10_u32, 20] {
            items_map.insert(
                id,
                ListingMultiViewData {
                    item_id: id,
                    last_upload_time: 0,
                    listings: vec![],
                    recent_history: vec![],
                    current_average_price: 0.0,
                    current_average_price_nq: 0.0,
                    current_average_price_hq: 0.0,
                    regular_sale_velocity: 0.0,
                    nq_sale_velocity: 0.0,
                    hq_sale_velocity: 0.0,
                    average_price: 0.0,
                    average_price_nq: 0.0,
                    average_price_hq: 0.0,
                    min_price: 0.0,
                    min_price_nq: 0.0,
                    min_price_hq: 0.0,
                    max_price: 0.0,
                    max_price_nq: 0.0,
                    max_price_hq: 0.0,
                    stack_size_histogram: HashMap::new(),
                    stack_size_histogram_nq: HashMap::new(),
                    stack_size_histogram_hq: HashMap::new(),
                    world_upload_times: None,
                },
            );
        }
        let view = MarketView::MultiView(CurrentlyShownMultiView {
            item_ids: vec![10, 20],
            items: items_map,
            unresolved_items: vec![],
            dc_name: None,
        });
        let mut got: Vec<i32> = view.items().map(|(id, _, _)| id.0).collect();
        got.sort();
        assert_eq!(got, vec![10, 20]);
    }

    #[test]
    fn no_items_error_displays_human_message() {
        let e = Error::NoItems;
        assert_eq!(e.to_string(), "No items were suggested");
    }

    #[test]
    fn bad_id_error_displays_id_in_message() {
        let e = Error::BadId(12345);
        assert!(e.to_string().contains("12345"));
    }

    #[test]
    fn item_id_serde_roundtrip() {
        let id = ItemId(99);
        let s = serde_json::to_string(&id).unwrap();
        let back: ItemId = serde_json::from_str(&s).unwrap();
        assert_eq!(id, back);
    }

    #[test]
    fn world_id_ordering() {
        assert!(WorldId(1) < WorldId(2));
        assert_eq!(WorldId(7), WorldId(7));
    }

    #[tokio::test]
    async fn marketboard_current_data_with_no_items_returns_no_items_error() {
        let client = UniversalisClient::new("ultros-test");
        let err = client
            .marketboard_current_data("Aether", &[])
            .await
            .unwrap_err();
        assert!(matches!(err, Error::NoItems));
    }
}

#[cfg(test)]
mod origin_test {
    use super::{api_url, origin, socket_url};

    #[test]
    fn unset_or_blank_uses_the_public_feed() {
        for unset in [None, Some(String::new()), Some("  ".to_owned())] {
            let origin = origin(unset);
            assert_eq!(api_url(&origin), "https://universalis.app/api/v2");
            assert_eq!(socket_url(&origin), "wss://universalis.app/api/ws");
        }
    }

    #[test]
    fn a_stand_in_moves_both_the_api_and_the_socket() {
        let origin = origin(Some("http://127.0.0.1:9000/".to_owned()));
        assert_eq!(api_url(&origin), "http://127.0.0.1:9000/api/v2");
        assert_eq!(socket_url(&origin), "ws://127.0.0.1:9000/api/ws");
    }
}
