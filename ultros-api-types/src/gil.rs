//! Private per-account gil tracking contracts shared between the Dalamud
//! plugin, backend APIs, and website dashboard.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Maximum gil a single character pocket or single retainer can hold in FFXIV.
pub const MAX_SINGLE_WALLET_GIL: i64 = 999_999_999;

/// Categorized source for a gil balance change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GilCategory {
    RetainerSale,
    MarketPurchase,
    VendorBuy,
    VendorSell,
    Teleport,
    Repair,
    Meld,
    QuestDuty,
    Trade,
    Mail,
    RetainerTransfer,
    FcChest,
    Other,
}

impl GilCategory {
    pub const ALL: &'static [Self] = &[
        Self::RetainerSale,
        Self::MarketPurchase,
        Self::VendorBuy,
        Self::VendorSell,
        Self::Teleport,
        Self::Repair,
        Self::Meld,
        Self::QuestDuty,
        Self::Trade,
        Self::Mail,
        Self::RetainerTransfer,
        Self::FcChest,
        Self::Other,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RetainerSale => "retainer_sale",
            Self::MarketPurchase => "market_purchase",
            Self::VendorBuy => "vendor_buy",
            Self::VendorSell => "vendor_sell",
            Self::Teleport => "teleport",
            Self::Repair => "repair",
            Self::Meld => "meld",
            Self::QuestDuty => "quest_duty",
            Self::Trade => "trade",
            Self::Mail => "mail",
            Self::RetainerTransfer => "retainer_transfer",
            Self::FcChest => "fc_chest",
            Self::Other => "other",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "retainer_sale" => Some(Self::RetainerSale),
            "market_purchase" => Some(Self::MarketPurchase),
            "vendor_buy" => Some(Self::VendorBuy),
            "vendor_sell" => Some(Self::VendorSell),
            "teleport" => Some(Self::Teleport),
            "repair" => Some(Self::Repair),
            "meld" => Some(Self::Meld),
            "quest_duty" => Some(Self::QuestDuty),
            "trade" => Some(Self::Trade),
            "mail" => Some(Self::Mail),
            "retainer_transfer" => Some(Self::RetainerTransfer),
            "fc_chest" => Some(Self::FcChest),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    /// Neutral transfers between the player's own pocket/retainers or FC chest.
    /// Excluded from gross income/expense totals unless explicitly toggled on.
    pub const fn is_transfer(self) -> bool {
        matches!(self, Self::RetainerTransfer | Self::FcChest)
    }
}

/// Selectable dashboard timeframe window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GilTimeframe {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[default]
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
    #[serde(rename = "1y")]
    Year,
    #[serde(rename = "all")]
    All,
}

impl GilTimeframe {
    pub const ALL: &'static [Self] = &[
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::Year,
        Self::All,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
            Self::Quarter => "90d",
            Self::Year => "1y",
            Self::All => "all",
        }
    }

    pub fn parse_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "24h" | "1d" | "day" => Some(Self::Day),
            "7d" | "week" => Some(Self::Week),
            "30d" | "month" => Some(Self::Month),
            "90d" | "quarter" => Some(Self::Quarter),
            "1y" | "365d" | "year" => Some(Self::Year),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub const fn days(self) -> Option<i64> {
        match self {
            Self::Day => Some(1),
            Self::Week => Some(7),
            Self::Month => Some(30),
            Self::Quarter => Some(90),
            Self::Year => Some(365),
            Self::All => None,
        }
    }
}

/// Retainer gil observed at a summoning bell. Raw content IDs are HMACed on the
/// server and never stored verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedRetainerGil {
    pub content_id: String,
    pub name: String,
    pub gil: i64,
}

/// A private receipt, never a balance change. Only the retainer history window
/// identifies the seller. A live sale notification can omit the stack size.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GilSaleReceipt {
    pub sold_at: DateTime<Utc>,
    pub item_id: i32,
    pub hq: bool,
    pub quantity: Option<i32>,
    pub net_gil: i64,
    pub retainer_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GilSaleSource {
    History,
    Notification,
    Inferred,
}

/// One balance observation from the plugin. `retainers` is `Some` when the
/// complete summoning-bell retainer roster was loaded, and `None` when only
/// pocket gil was observed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GilSnapshotUpload {
    pub snapshot_id: String,
    pub observed_at: DateTime<Utc>,
    pub pocket_gil: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retainers: Option<Vec<ObservedRetainerGil>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sales: Vec<GilSaleReceipt>,
}

/// One categorized transaction ledger event observed by the plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GilEventUpload {
    pub event_id: String,
    pub observed_at: DateTime<Utc>,
    pub category: GilCategory,
    pub pocket_delta: i64,
    pub retainer_delta: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retainer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hq: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity: Option<i32>,
}

/// Bounded idempotent upload batch for one logged-in character.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GilSyncBatch {
    pub operation_id: String,
    pub character_content_id: String,
    pub character_name: String,
    pub home_world: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gil_epoch: Option<i64>,
    #[serde(default)]
    pub snapshots: Vec<GilSnapshotUpload>,
    #[serde(default)]
    pub events: Vec<GilEventUpload>,
}

/// Server acknowledgement for an accepted gil sync batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilSyncReceipt {
    pub character_id: String,
    pub gil_epoch: i64,
    pub accepted_snapshots: usize,
    pub accepted_events: usize,
    pub pocket_gil: i64,
    pub retainer_gil: i64,
    pub total_gil: i64,
}

/// Per-character gil upload consent update (plugin or website).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GilConsentUpdate {
    pub enabled: bool,
    #[serde(default)]
    pub delete_history: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilRetainerSummary {
    pub id: String,
    pub name: String,
    pub gil: i64,
    pub observed_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilCharacterSummary {
    pub id: String,
    pub name: String,
    pub home_world: i32,
    #[serde(default)]
    pub claimed_character_id: Option<i32>,
    pub gil_enabled: bool,
    pub gil_epoch: i64,
    pub pocket_gil: i64,
    pub retainer_gil: i64,
    pub total_gil: i64,
    #[serde(default)]
    pub retainers: Vec<GilRetainerSummary>,
    pub period_net: i64,
    pub period_earned: i64,
    pub period_spent: i64,
    pub last_observed_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilBalancePoint {
    pub timestamp: DateTime<Utc>,
    pub pocket_gil: i64,
    pub retainer_gil: i64,
    pub total_gil: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilCharacterSeries {
    pub character_id: String,
    pub name: String,
    pub home_world: i32,
    pub points: Vec<GilBalancePoint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilDailyNet {
    pub day: String,
    pub net: i64,
    pub earned: i64,
    pub spent: i64,
    pub transfer_net: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilCategoryTotal {
    pub category: GilCategory,
    pub earned: i64,
    pub spent: i64,
    pub net: i64,
    pub count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilLedgerEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sale_source: Option<GilSaleSource>,
    /// Actual sale time, when available. Bucketing still uses observed_at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sold_at: Option<DateTime<Utc>>,
    pub id: String,
    pub character_id: String,
    pub character_name: String,
    pub home_world: i32,
    pub observed_at: DateTime<Utc>,
    pub category: GilCategory,
    pub pocket_delta: i64,
    pub retainer_delta: i64,
    pub net_delta: i64,
    #[serde(default)]
    pub retainer_name: Option<String>,
    #[serde(default)]
    pub item_id: Option<i32>,
    #[serde(default)]
    pub hq: Option<bool>,
    #[serde(default)]
    pub quantity: Option<i32>,
}

/// One page of the account ledger, requested by the plugin. This is a body
/// because plugin routes reject query strings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GilLedgerRequest {
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: i64,
    #[serde(default)]
    pub character_id: Option<String>,
    /// Empty means every category.
    #[serde(default)]
    pub categories: Vec<GilCategory>,
    /// Transfers are not income or spending, so they are left out by default.
    #[serde(default)]
    pub include_transfers: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilLedgerResponse {
    /// Newest first.
    pub events: Vec<GilLedgerEvent>,
    pub has_more: bool,
}

/// Compact summary for `/profile`, sidebar visibility, and the plugin Gil tab.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilOverview {
    pub has_data: bool,
    pub total_gil: i64,
    pub pocket_gil: i64,
    pub retainer_gil: i64,
    pub net_24h: i64,
    pub net_7d: i64,
    pub net_30d: i64,
    pub characters: Vec<GilCharacterSummary>,
}

/// Full analytics payload for `/profile/gil`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GilDashboardResponse {
    pub range: GilTimeframe,
    pub has_data: bool,
    pub total_gil: i64,
    pub pocket_gil: i64,
    pub retainer_gil: i64,
    pub period_net: i64,
    pub period_earned: i64,
    pub period_spent: i64,
    pub daily_avg_net: i64,
    pub characters: Vec<GilCharacterSummary>,
    pub account_series: Vec<GilBalancePoint>,
    pub character_series: Vec<GilCharacterSeries>,
    pub daily_net: Vec<GilDailyNet>,
    pub categories: Vec<GilCategoryTotal>,
    pub events: Vec<GilLedgerEvent>,
    pub has_more_events: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gil_categories_round_trip_and_classify_transfers() {
        for &cat in GilCategory::ALL {
            assert_eq!(GilCategory::from_db_str(cat.as_str()), Some(cat));
            let json = serde_json::to_string(&cat).unwrap();
            assert_eq!(json, format!("\"{}\"", cat.as_str()));
            let parsed: GilCategory = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, cat);
        }
        assert!(GilCategory::RetainerTransfer.is_transfer());
        assert!(GilCategory::FcChest.is_transfer());
        assert!(!GilCategory::RetainerSale.is_transfer());
        assert!(!GilCategory::MarketPurchase.is_transfer());
        assert_eq!(GilCategory::from_db_str("unknown"), None);
    }

    #[test]
    fn gil_timeframes_round_trip() {
        for &tf in GilTimeframe::ALL {
            assert_eq!(GilTimeframe::parse_str(tf.as_str()), Some(tf));
            let json = serde_json::to_string(&tf).unwrap();
            let parsed: GilTimeframe = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, tf);
        }
        assert_eq!(GilTimeframe::parse_str("invalid"), None);
    }
}
