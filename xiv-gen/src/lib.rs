#![allow(unused_imports, dead_code)]

#[cfg(feature = "csv_to_rkyv")]
pub mod csv_to_rkyv;

pub mod browser;
mod deserialize_custom;
pub mod id_map;
pub mod subrow_key;

use deserialize_custom::*;
pub use id_map::{IdMap, RowId};
use rkyv::{Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use xiv_gen_macros::FromCsv;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
)]
#[archive(check_bytes)]
pub enum Language {
    En,
    Ja,
    De,
    Fr,
    Cn,
    Ko,
    Tc,
}

impl Language {
    pub fn to_path_part(&self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Ja => "ja",
            Language::De => "de",
            Language::Fr => "fr",
            Language::Cn => "cn",
            Language::Ko => "ko",
            Language::Tc => "tc",
        }
    }
}

pub fn data_version() -> &'static str {
    env!("GIT_HASH")
}

pub trait FromCsv {
    fn from_csv_row(header: &[String], row: &csv::StringRecord) -> Self;
}

pub trait HasId {
    type Id;
    fn get_id(&self) -> Self::Id;
}

// Define ID types
macro_rules! define_id {
    ($name:ident) => {
        #[derive(
            Debug,
            Clone,
            Copy,
            Serialize,
            Deserialize,
            PartialEq,
            Eq,
            Hash,
            Archive,
            RkyvDeserialize,
            RkyvSerialize,
            derive_more::FromStr,
            Default,
        )]
        #[archive(check_bytes)]
        // The archived form of an Id newtype is used directly as a HashMap key
        // in archived `Data`, so it has to implement Hash + Eq.
        #[archive_attr(derive(PartialEq, Eq, Hash))]
        pub struct $name(pub i32);

        impl $crate::id_map::RowId for $name {
            fn row_id(&self) -> i32 {
                self.0
            }
        }
    };
}

define_id!(ItemId);
define_id!(RecipeId);
define_id!(ClassJobId);
define_id!(ClassJobCategoryId);
define_id!(BaseParamId);
define_id!(ItemUiCategoryId);
define_id!(ItemSearchCategoryId);
define_id!(ItemSortCategoryId);
define_id!(GilShopId);
define_id!(SpecialShopId);
define_id!(RetainerTaskId);
define_id!(RetainerTaskNormalId);
define_id!(RecipeLevelTableId);
define_id!(CollectablesShopId);
define_id!(CollectablesShopItemId);
define_id!(CollectablesShopRewardScripId);
define_id!(CraftLeveId);
define_id!(TopicSelectId);
define_id!(PreHandlerId);
define_id!(LeveId);
define_id!(LeveRewardItemId);
define_id!(LeveRewardItemGroupId);
define_id!(ENpcBaseId);
define_id!(ENpcResidentId);
define_id!(CompanyCraftSequenceId);
define_id!(CompanyCraftPartId);
define_id!(CompanyCraftProcessId);
define_id!(CompanyCraftSupplyItemId);
define_id!(CompanyCraftDraftCategoryId);
define_id!(CompanyCraftTypeId);
define_id!(CompanyCraftDraftId);
define_id!(MapId);
define_id!(PlaceNameId);
define_id!(TerritoryTypeId);

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "Item")]
pub struct Item {
    #[xiv_gen(column = "#")]
    pub key_id: ItemId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "Description")]
    pub description: String,
    #[xiv_gen(column = "Icon")]
    pub icon: i32,
    #[xiv_gen(column = "ItemUICategory")]
    pub item_ui_category: i32,
    #[xiv_gen(column = "ItemSearchCategory")]
    pub item_search_category: i32,
    #[xiv_gen(column = "BaseParam[{}]", count = 6)]
    pub base_param: [u8; 6],
    #[xiv_gen(column = "BaseParamValue[{}]", count = 6)]
    pub base_param_value: [i16; 6],
    #[xiv_gen(column = "BaseParamSpecial[{}]", count = 6)]
    pub base_param_special: [u8; 6],
    #[xiv_gen(column = "BaseParamValueSpecial[{}]", count = 6)]
    pub base_param_value_special: [i16; 6],
    #[xiv_gen(column = "ItemSortCategory")]
    pub item_sort_category: i32,
    #[xiv_gen(column = "LevelItem")]
    pub level_item: i32,
    #[xiv_gen(column = "SubcategorySort", default_if_missing = "0")]
    pub subcategory_sort: i32,
    #[xiv_gen(column = "LevelEquip")]
    pub level_equip: i32,
    #[xiv_gen(column = "CanBeHq")]
    pub can_be_hq: bool,
    #[xiv_gen(column = "IsCollectable")]
    pub is_collectable: bool,
    #[xiv_gen(column = "PriceMid")]
    pub price_mid: u32,
    #[xiv_gen(column = "PriceLow")]
    pub price_low: u32,
    #[xiv_gen(column = "StackSize")]
    pub stack_size: u32,
    #[xiv_gen(column = "ClassJobCategory")]
    pub class_job_category: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "Recipe")]
pub struct Recipe {
    #[xiv_gen(column = "#")]
    pub key_id: RecipeId,
    #[xiv_gen(column = "ItemResult")]
    pub item_result: i32,
    #[xiv_gen(column = "AmountResult")]
    pub amount_result: i32,
    #[xiv_gen(column = "Ingredient[{}]", count = 8)]
    pub ingredient: [i32; 8],
    #[xiv_gen(column = "AmountIngredient[{}]", count = 8)]
    pub amount_ingredient: [i32; 8],
    #[xiv_gen(column = "CraftType")]
    pub craft_type: i32,
    #[xiv_gen(column = "RecipeLevelTable")]
    pub recipe_level_table: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ClassJob")]
pub struct ClassJob {
    #[xiv_gen(column = "#")]
    pub key_id: ClassJobId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "Abbreviation")]
    pub abbreviation: String,
    #[xiv_gen(column = "JobIndex")]
    pub job_index: i8,
    #[xiv_gen(column = "DohDolJobIndex")]
    pub doh_dol_job_index: i8,
    #[xiv_gen(column = "UIPriority")]
    pub ui_priority: u32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ClassJobCategory")]
pub struct ClassJobCategory {
    #[xiv_gen(column = "#")]
    pub key_id: ClassJobCategoryId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "ADV")]
    pub adv: bool,
    #[xiv_gen(column = "GLA")]
    pub gla: bool,
    #[xiv_gen(column = "PGL")]
    pub pgl: bool,
    #[xiv_gen(column = "MRD")]
    pub mrd: bool,
    #[xiv_gen(column = "LNC")]
    pub lnc: bool,
    #[xiv_gen(column = "ARC")]
    pub arc: bool,
    #[xiv_gen(column = "CNJ")]
    pub cnj: bool,
    #[xiv_gen(column = "THM")]
    pub thm: bool,
    #[xiv_gen(column = "CRP")]
    pub crp: bool,
    #[xiv_gen(column = "BSM")]
    pub bsm: bool,
    #[xiv_gen(column = "ARM")]
    pub arm: bool,
    #[xiv_gen(column = "GSM")]
    pub gsm: bool,
    #[xiv_gen(column = "LTW")]
    pub ltw: bool,
    #[xiv_gen(column = "WVR")]
    pub wvr: bool,
    #[xiv_gen(column = "ALC")]
    pub alc: bool,
    #[xiv_gen(column = "CUL")]
    pub cul: bool,
    #[xiv_gen(column = "MIN")]
    pub min: bool,
    #[xiv_gen(column = "BTN")]
    pub btn: bool,
    #[xiv_gen(column = "FSH")]
    pub fsh: bool,
    #[xiv_gen(column = "PLD")]
    pub pld: bool,
    #[xiv_gen(column = "MNK")]
    pub mnk: bool,
    #[xiv_gen(column = "WAR")]
    pub war: bool,
    #[xiv_gen(column = "DRG")]
    pub drg: bool,
    #[xiv_gen(column = "BRD")]
    pub brd: bool,
    #[xiv_gen(column = "WHM")]
    pub whm: bool,
    #[xiv_gen(column = "BLM")]
    pub blm: bool,
    #[xiv_gen(column = "ACN")]
    pub acn: bool,
    #[xiv_gen(column = "SMN")]
    pub smn: bool,
    #[xiv_gen(column = "SCH")]
    pub sch: bool,
    #[xiv_gen(column = "ROG")]
    pub rog: bool,
    #[xiv_gen(column = "NIN")]
    pub nin: bool,
    #[xiv_gen(column = "MCH")]
    pub mch: bool,
    #[xiv_gen(column = "DRK")]
    pub drk: bool,
    #[xiv_gen(column = "AST")]
    pub ast: bool,
    #[xiv_gen(column = "SAM")]
    pub sam: bool,
    #[xiv_gen(column = "RDM")]
    pub rdm: bool,
    #[xiv_gen(column = "BLU")]
    pub blu: bool,
    #[xiv_gen(column = "GNB")]
    pub gnb: bool,
    #[xiv_gen(column = "DNC")]
    pub dnc: bool,
    #[xiv_gen(column = "RPR")]
    pub rpr: bool,
    #[xiv_gen(column = "SGE")]
    pub sge: bool,
    #[xiv_gen(column = "VPR")]
    pub vpr: bool,
    #[xiv_gen(column = "PCT")]
    pub pct: bool,
    #[xiv_gen(column = "BST")]
    pub bst: bool,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "BaseParam")]
pub struct BaseParam {
    #[xiv_gen(column = "#")]
    pub key_id: BaseParamId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "Description")]
    pub description: String,
    #[xiv_gen(column = "OrderPriority")]
    pub order_priority: u8,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "SpecialShop")]
pub struct SpecialShop {
    #[xiv_gen(column = "#")]
    pub key_id: SpecialShopId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "Item[{}].Item[0]", count = 60)]
    pub item: Vec<u16>,
    #[xiv_gen(column = "Item[{}].Item[0]", count = 60)]
    pub item_receive_0: Vec<u16>,
    #[xiv_gen(column = "Item[{}].ReceiveCount[0]", count = 60)]
    pub count_receive_0: Vec<u32>,
    #[xiv_gen(column = "Item[{}].Item[1]", count = 60)]
    pub item_receive_1: Vec<u16>,
    #[xiv_gen(column = "Item[{}].ReceiveCount[1]", count = 60)]
    pub count_receive_1: Vec<u32>,
    /// The item paid, as an item id. In the sheet a tomestone or scrip cost is
    /// not an item id but an index (`Item[n].CostType[k]` 2 or 3, see
    /// `csv_to_rkyv::resolve_currency_costs`); the pack generator rewrites
    /// those to the item they stand for, so every value here is an `Item` key.
    #[xiv_gen(column = "Item[{}].ItemCost[0]", count = 60)]
    pub item_cost_0: Vec<u16>,
    #[xiv_gen(column = "Item[{}].CurrencyCost[0]", count = 60)]
    pub count_cost_0: Vec<u32>,
    #[xiv_gen(column = "Item[{}].ItemCost[1]", count = 60)]
    pub item_cost_1: Vec<u16>,
    #[xiv_gen(column = "Item[{}].CurrencyCost[1]", count = 60)]
    pub count_cost_1: Vec<u32>,
    #[xiv_gen(column = "Item[{}].ItemCost[2]", count = 60)]
    pub item_cost_2: Vec<u16>,
    #[xiv_gen(column = "Item[{}].CurrencyCost[2]", count = 60)]
    pub count_cost_2: Vec<u32>,
}

/// One line of a special shop: what is handed over and what it costs, with
/// the empty slots of the sheet's fixed-width layout already dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecialShopEntry {
    /// Slot index within the shop, for stable keys.
    pub slot: usize,
    pub receive: Vec<(ItemId, u32)>,
    pub cost: Vec<(ItemId, u32)>,
}

impl SpecialShop {
    /// The shop's trades in slot order, skipping slots that hand over nothing.
    /// A trade with no cost at all is kept (a handful of quest hand-outs are
    /// modelled that way).
    pub fn entries(&self) -> impl Iterator<Item = SpecialShopEntry> + '_ {
        let pair = |items: &[u16], counts: &[u32], slot: usize| -> Option<(ItemId, u32)> {
            let item = *items.get(slot)?;
            (item != 0).then(|| (ItemId(item as i32), counts.get(slot).copied().unwrap_or(0)))
        };
        (0..self.item_receive_0.len().max(self.item_receive_1.len())).filter_map(move |slot| {
            let receive: Vec<_> = [
                pair(&self.item_receive_0, &self.count_receive_0, slot),
                pair(&self.item_receive_1, &self.count_receive_1, slot),
            ]
            .into_iter()
            .flatten()
            .collect();
            if receive.is_empty() {
                return None;
            }
            let cost = [
                pair(&self.item_cost_0, &self.count_cost_0, slot),
                pair(&self.item_cost_1, &self.count_cost_1, slot),
                pair(&self.item_cost_2, &self.count_cost_2, slot),
            ]
            .into_iter()
            .flatten()
            .collect();
            Some(SpecialShopEntry {
                slot,
                receive,
                cost,
            })
        })
    }
}

/// The scrip a `CollectablesShopRewardScrip.Currency` value (or a
/// `SpecialShop` scrip-index cost) stands for. The numbering is the game's
/// own and has no sheet: `2`/`4` are the purple crafter/gatherer pair and
/// `6`/`7` the orange (level 100) pair; `2`/`4` were the white scrips until
/// 7.0 retired them, and the rows still using them are purple exchanges now.
pub fn scrip_item(currency: u32) -> Option<ItemId> {
    match currency {
        2 => Some(ItemId(33913)), // Purple Crafters' Scrip
        4 => Some(ItemId(33914)), // Purple Gatherers' Scrip
        6 => Some(ItemId(41784)), // Orange Crafters' Scrip
        7 => Some(ItemId(41785)), // Orange Gatherers' Scrip
        _ => None,
    }
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "Leve")]
pub struct Leve {
    #[xiv_gen(column = "#")]
    pub key_id: LeveId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "LeveRewardItem")]
    pub leve_reward_item: i32,
    #[xiv_gen(column = "ClassJobCategory")]
    pub class_job_category: i32,
    #[xiv_gen(column = "ClassJobLevel")]
    pub class_job_level: i8,
    #[xiv_gen(column = "GilReward")]
    pub gil_reward: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "LeveRewardItem")]
pub struct LeveRewardItem {
    #[xiv_gen(column = "#")]
    pub key_id: LeveRewardItemId,
    #[xiv_gen(column = "LeveRewardItemGroup[{}]", count = 8)]
    pub leve_reward_item_group: [u16; 8],
    // Add these fields because they are used in related_items.rs
    #[xiv_gen(column = "LeveRewardItemGroup[0]")]
    pub leve_reward_item_group_0: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[1]")]
    pub leve_reward_item_group_1: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[2]")]
    pub leve_reward_item_group_2: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[3]")]
    pub leve_reward_item_group_3: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[4]")]
    pub leve_reward_item_group_4: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[5]")]
    pub leve_reward_item_group_5: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[6]")]
    pub leve_reward_item_group_6: u16,
    #[xiv_gen(column = "LeveRewardItemGroup[7]")]
    pub leve_reward_item_group_7: u16,
    #[xiv_gen(column = "ProbabilityPercent[0]")]
    pub probability_percent_0: u8,
    #[xiv_gen(column = "ProbabilityPercent[1]")]
    pub probability_percent_1: u8,
    #[xiv_gen(column = "ProbabilityPercent[2]")]
    pub probability_percent_2: u8,
    #[xiv_gen(column = "ProbabilityPercent[3]")]
    pub probability_percent_3: u8,
    #[xiv_gen(column = "ProbabilityPercent[4]")]
    pub probability_percent_4: u8,
    #[xiv_gen(column = "ProbabilityPercent[5]")]
    pub probability_percent_5: u8,
    #[xiv_gen(column = "ProbabilityPercent[6]")]
    pub probability_percent_6: u8,
    #[xiv_gen(column = "ProbabilityPercent[7]")]
    pub probability_percent_7: u8,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "LeveRewardItemGroup")]
pub struct LeveRewardItemGroup {
    #[xiv_gen(column = "#")]
    pub key_id: LeveRewardItemGroupId,
    #[xiv_gen(column = "Item[{}]", count = 9)]
    pub item: [u16; 9],
    // Add individual fields for convenience
    #[xiv_gen(column = "Item[0]")]
    pub item_0: u16,
    #[xiv_gen(column = "Item[1]")]
    pub item_1: u16,
    #[xiv_gen(column = "Item[2]")]
    pub item_2: u16,
    #[xiv_gen(column = "Item[3]")]
    pub item_3: u16,
    #[xiv_gen(column = "Item[4]")]
    pub item_4: u16,
    #[xiv_gen(column = "Item[5]")]
    pub item_5: u16,
    #[xiv_gen(column = "Item[6]")]
    pub item_6: u16,
    #[xiv_gen(column = "Item[7]")]
    pub item_7: u16,
    #[xiv_gen(column = "Item[8]")]
    pub item_8: u16,
    #[xiv_gen(column = "Count[0]")]
    pub count_0: u8,
    #[xiv_gen(column = "Count[1]")]
    pub count_1: u8,
    #[xiv_gen(column = "Count[2]")]
    pub count_2: u8,
    #[xiv_gen(column = "Count[3]")]
    pub count_3: u8,
    #[xiv_gen(column = "Count[4]")]
    pub count_4: u8,
    #[xiv_gen(column = "Count[5]")]
    pub count_5: u8,
    #[xiv_gen(column = "Count[6]")]
    pub count_6: u8,
    #[xiv_gen(column = "Count[7]")]
    pub count_7: u8,
    #[xiv_gen(column = "Count[8]")]
    pub count_8: u8,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ENpcBase")]
pub struct ENpcBase {
    #[xiv_gen(column = "#")]
    pub key_id: ENpcBaseId,
    #[xiv_gen(column = "ENpcData[{}]", count = 32)]
    pub e_npc_data: [u32; 32],
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ENpcResident")]
pub struct ENpcResident {
    #[xiv_gen(column = "#")]
    pub key_id: ENpcResidentId,
    #[xiv_gen(column = "Singular")]
    pub singular: String,
    /// The game's own hint for which map of a multi-map city the NPC belongs
    /// to (Ul'dah's Merchant Strip), or 0. Used when placing NPCs from the
    /// client's layout files.
    #[xiv_gen(column = "Map", default_if_missing = "0")]
    pub map: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "GilShop")]
pub struct GilShop {
    #[xiv_gen(column = "#")]
    pub key_id: GilShopId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    /// The seasonal-event occurrence this shop belongs to, or 0 for a shop
    /// that stands year-round.
    ///
    /// Kept as the raw id rather than folded away entirely: naming an event
    /// needs a hand-kept table (`Festival.Name` is blank for all 262 rows) and
    /// shipping the id means that table can be added without regenerating the
    /// packs. [`GilShopItem::availability`] already carries the derived verdict.
    ///
    /// Filled in after parsing, from the English sheet — the CN/KO/TC forks use
    /// the SaintCoinach header layout, where this column has no name to match.
    #[xiv_gen(skip)]
    pub festival_id: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "GilShopItem")]
pub struct GilShopItem {
    #[xiv_gen(column = "#")]
    pub key_id: crate::subrow_key::SubrowKey<GilShopId>,
    #[xiv_gen(column = "Item")]
    pub item: i32,
    /// Whether a player can actually walk up and buy this row today.
    ///
    /// Resolved at pack-generation time from the row's own `QuestRequired` /
    /// `AchievementRequired` and its shop's `FestivalId` / `Quest`, plus the
    /// category of whatever quest or achievement those name. Not a CSV column
    /// — see [`VendorAvailability`].
    #[xiv_gen(skip)]
    pub availability: VendorAvailability,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "PlaceName")]
pub struct PlaceName {
    #[xiv_gen(column = "#")]
    pub key_id: PlaceNameId,
    #[xiv_gen(column = "Name")]
    pub name: String,
}

/// One in-game map image and the transform from world space onto it.
///
/// Read from the English sheet whatever the pack's language: every column is
/// an id or a number, and the CN/KO/TC forks' SaintCoinach header layout does
/// not name them all.
#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "Map")]
pub struct Map {
    #[xiv_gen(column = "#")]
    pub key_id: MapId,
    /// Texture path stem, e.g. `f1t1/00`: the image lives at
    /// `ui/map/f1t1/00/f1t100_m.tex` in the client.
    #[xiv_gen(column = "Id")]
    pub id: String,
    /// Map scale in percent; 100 for a field zone, 200 for a city.
    #[xiv_gen(column = "SizeFactor")]
    pub size_factor: i32,
    #[xiv_gen(column = "PlaceNameRegion")]
    pub place_name_region: i32,
    #[xiv_gen(column = "PlaceName")]
    pub place_name: i32,
    /// Sub-area name for a multi-map territory (`Merchant Strip`), else 0.
    #[xiv_gen(column = "PlaceNameSub")]
    pub place_name_sub: i32,
    #[xiv_gen(column = "TerritoryType")]
    pub territory_type: i32,
    #[xiv_gen(column = "OffsetX")]
    pub offset_x: i32,
    #[xiv_gen(column = "OffsetY")]
    pub offset_y: i32,
}

impl Map {
    /// Fraction (0..1) across the map image where map coordinate `coord`
    /// (the `X: 11.8` a player reads off the in-game map) lands.
    ///
    /// Inverse of [`map_coordinate`] up to the world offset, which the image
    /// already absorbs.
    pub fn fraction(&self, coord: f32) -> f32 {
        (coord - 1.0) * (self.size_factor as f32 / 100.0) / 41.0
    }
}

/// World X/Z -> the map coordinate players see, per
/// <https://github.com/xivapi/ffxiv-datamining/blob/master/docs/MapCoordinates.md>.
///
/// `size_factor` and `offset` come from the [`Map`] row; world Y is elevation
/// and never takes part.
pub fn map_coordinate(position: f32, size_factor: i32, offset: i32) -> f32 {
    let factor = size_factor as f32 / 100.0;
    41.0 / factor * (((position + offset as f32) * factor + 1024.0) / 2048.0) + 1.0
}

/// Read from the English sheet, like [`Map`]: only ids are used.
#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "TerritoryType")]
pub struct TerritoryType {
    #[xiv_gen(column = "#")]
    pub key_id: TerritoryTypeId,
    /// Zone code such as `f1t1`; instanced copies of a zone carry other names.
    #[xiv_gen(column = "Name")]
    pub name: String,
    /// Layout path stem (`ffxiv/fst_f1/twn/f1t1/level/f1t1`); its directory
    /// holds the `.lgb` files that place the zone's NPCs.
    #[xiv_gen(column = "Bg")]
    pub bg: String,
    #[xiv_gen(column = "PlaceName")]
    pub place_name: i32,
    /// The territory's main map; multi-map cities have more in [`Map`].
    #[xiv_gen(column = "Map")]
    pub map: i32,
}

/// Where an NPC stands, extracted from the client's `.lgb` layout files at
/// pack generation (see `game-data-pack`). Not a CSV sheet.
///
/// The `Level` sheet only places NPCs that quests reference; the layout files
/// place every vendor that stands in the world. NPCs spawned inside player
/// estates (housing servants) have no placement at all.
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Archive, RkyvDeserialize, RkyvSerialize,
)]
#[archive(check_bytes)]
pub struct NpcPlacement {
    pub map: MapId,
    pub territory: TerritoryTypeId,
    /// Map coordinates as the player reads them (`X: 11.8, Y: 13.4`).
    pub x: f32,
    pub y: f32,
    /// Seasonal event whose layer places the NPC, or 0 for a year-round spot.
    pub festival_id: u16,
}

/// How reachable a gil-shop row is, ordered from least to most restricted.
///
/// The game gates shop rows in two places — `GilShop` carries `FestivalId` and
/// `Quest`, `GilShopItem` carries `QuestRequired` and `AchievementRequired` —
/// and neither column says how hard the gate is. A row gated on an achievement
/// may be a sightseeing-log entry anyone can still earn, or a 2013 seasonal
/// quest that will never be offered again; the difference is only visible in
/// the *category* of the referenced row. That resolution happens once during
/// pack generation (see `csv_to_rkyv::classify_availability`), because the
/// sheets it needs are far too large to ship.
///
/// `Ord` runs least- to most-restricted, so the easiest way to obtain an item
/// sold by several shops is the `min` over its rows.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
)]
#[archive(check_bytes)]
#[repr(u8)]
pub enum VendorAvailability {
    /// No gate: any character can buy it right now.
    #[default]
    Open,
    /// Behind a quest or achievement that is still obtainable — main-scenario
    /// progress, a guild supplier unlock, a sightseeing-log entry. Restricted,
    /// but not a dead end: a player who wants the item can go get access.
    Unlockable,
    /// The shop itself is bound to a seasonal event (`GilShop.FestivalId`), so
    /// the vendor is only present while that event runs.
    ///
    /// Note `FestivalId` identifies an *occurrence*, not an event: the fireworks
    /// vendor has a different id for each year's Rising. So a row marked here is
    /// buyable only if this particular occurrence is the live one, which for the
    /// overwhelming majority of ids means never again. Whether an id maps to a
    /// recurring event is not in the sheets and would need a hand-kept table.
    SeasonalShop,
    /// Gated on a quest or achievement belonging to a seasonal event, i.e. the
    /// player had to take part while it was running. The vendor may stand there
    /// year-round — the Calamity Salvager does — but only ever sells to those
    /// who already qualified.
    SeasonalUnlock,
}

impl VendorAvailability {
    /// Whether a player who does not already have access can go and buy this.
    ///
    /// False for both seasonal cases, which is what resale and crafting-cost
    /// surfaces should key on: pricing a flip against a vendor the buyer cannot
    /// reach is the bug in <https://github.com/akarras/ultros/issues/1362>.
    pub fn is_obtainable(self) -> bool {
        matches!(self, Self::Open | Self::Unlockable)
    }
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "TopicSelect")]
pub struct TopicSelect {
    #[xiv_gen(column = "#")]
    pub key_id: TopicSelectId,
    #[xiv_gen(column = "Shop[{}]", count = 10)]
    pub shop: [i32; 10],
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "PreHandler")]
pub struct PreHandler {
    #[xiv_gen(column = "#")]
    pub key_id: PreHandlerId,
    #[xiv_gen(column = "Target")]
    pub target: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ItemSearchCategory")]
pub struct ItemSearchCategory {
    #[xiv_gen(column = "#")]
    pub key_id: ItemSearchCategoryId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "Category")]
    pub category: u8,
    #[xiv_gen(column = "Order")]
    pub order: u8,
    #[xiv_gen(column = "ClassJob")]
    pub class_job: i8,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ItemUICategory")]
pub struct ItemUiCategory {
    #[xiv_gen(column = "#")]
    pub key_id: ItemUiCategoryId,
    #[xiv_gen(column = "Name")]
    pub name: String,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "ItemSortCategory")]
pub struct ItemSortCategory {
    #[xiv_gen(column = "#")]
    pub key_id: ItemSortCategoryId,
    #[xiv_gen(column = "Param")]
    pub param: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftSequence")]
pub struct CompanyCraftSequence {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftSequenceId,
    #[xiv_gen(column = "ResultItem")]
    pub result_item: i32,
    #[xiv_gen(column = "Category")]
    pub category: i32,
    #[xiv_gen(column = "CompanyCraftPart[{}]", count = 8)]
    pub company_craft_part: [i32; 8],
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftPart")]
pub struct CompanyCraftPart {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftPartId,
    #[xiv_gen(column = "CompanyCraftProcess[{}]", count = 3)]
    pub company_craft_process: [i32; 3],
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftProcess")]
pub struct CompanyCraftProcess {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftProcessId,
    #[xiv_gen(column = "SupplyItem[{}]", count = 12)]
    pub supply_item: [i32; 12],
    #[xiv_gen(column = "SetQuantity[{}]", count = 12)]
    pub set_quantity: [i32; 12],
    #[xiv_gen(column = "SetsRequired[{}]", count = 12)]
    pub sets_required: [i32; 12],
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftSupplyItem")]
pub struct CompanyCraftSupplyItem {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftSupplyItemId,
    #[xiv_gen(column = "Item")]
    pub item: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftDraftCategory")]
pub struct CompanyCraftDraftCategory {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftDraftCategoryId,
    #[xiv_gen(column = "Name")]
    pub name: String,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftType")]
pub struct CompanyCraftType {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftTypeId,
    #[xiv_gen(column = "Name")]
    pub name: String,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CompanyCraftDraft")]
pub struct CompanyCraftDraft {
    #[xiv_gen(column = "#")]
    pub key_id: CompanyCraftDraftId,
    #[xiv_gen(column = "Name")]
    pub name: String,
    #[xiv_gen(column = "RequiredItem[{}]", count = 3)]
    pub required_item: [i32; 3],
    #[xiv_gen(column = "RequiredItemCount[{}]", count = 3)]
    pub required_item_count: [i32; 3],
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "RetainerTask")]
pub struct RetainerTask {
    #[xiv_gen(column = "#")]
    pub key_id: RetainerTaskId,
    #[xiv_gen(column = "Task")]
    pub task: i32,
    #[xiv_gen(column = "ClassJobCategory")]
    pub class_job_category: i32,
    #[xiv_gen(column = "RetainerLevel")]
    pub retainer_level: u8,
    #[xiv_gen(column = "IsRandom")]
    pub is_random: bool,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "RetainerTaskNormal")]
pub struct RetainerTaskNormal {
    #[xiv_gen(column = "#")]
    pub key_id: RetainerTaskNormalId,
    #[xiv_gen(column = "Item")]
    pub item: i32,
    #[xiv_gen(column = "Quantity[0]")]
    pub quantity_0: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "RecipeLevelTable")]
pub struct RecipeLevelTable {
    #[xiv_gen(column = "#")]
    pub key_id: RecipeLevelTableId,
    #[xiv_gen(column = "ClassJobLevel")]
    pub class_job_level: i8,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CollectablesShop")]
pub struct CollectablesShop {
    #[xiv_gen(column = "#")]
    pub key_id: CollectablesShopId,
    /// Named for the material exchanges; the scrip counters' rows carry a
    /// Japanese label in every locale, so never title those by it.
    #[xiv_gen(column = "Name")]
    pub name: String,
    /// The `CollectablesShopItem` groups this shop offers, i.e. the integer half
    /// of that sheet's `<group>.<index>` key. Trailing slots are `0`.
    #[xiv_gen(column = "ShopItems[{}]", count = 11)]
    pub shop_items: [i32; 11],
    /// `1` for the turn-in counters that pay scrip, `2` for the material
    /// exchanges that hand back items. Both kinds fill in
    /// `CollectablesShopRewardScrip.Currency`, so this is the only column that
    /// separates them.
    #[xiv_gen(column = "RewardType")]
    pub reward_type: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CollectablesShopItem")]
pub struct CollectablesShopItem {
    #[xiv_gen(column = "#")]
    pub key_id: crate::subrow_key::SubrowKey<i32>,
    #[xiv_gen(column = "Item")]
    pub item: i32,
    #[xiv_gen(column = "CollectablesShopRewardScrip")]
    pub collectables_shop_reward_scrip: i32,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CollectablesShopRewardScrip")]
pub struct CollectablesShopRewardScrip {
    #[xiv_gen(column = "#")]
    pub key_id: CollectablesShopRewardScripId,
    #[xiv_gen(column = "Currency")]
    pub currency: i32,
    #[xiv_gen(column = "HighReward")]
    pub high_reward: i16,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    FromCsv,
)]
#[archive(check_bytes)]
#[xiv_gen(sheet = "CraftLeve")]
pub struct CraftLeve {
    #[xiv_gen(column = "#")]
    pub key_id: CraftLeveId,
    #[xiv_gen(column = "Leve")]
    pub leve: i32,
    #[xiv_gen(column = "Item[0]")]
    pub item_0: i32,
    #[xiv_gen(column = "ItemCount[0]")]
    pub item_count_0: i8,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Archive,
    RkyvDeserialize,
    RkyvSerialize,
    Default,
)]
#[archive(check_bytes)]
pub struct Data {
    pub items: IdMap<ItemId, Item>,
    pub recipes: IdMap<RecipeId, Recipe>,
    pub class_jobs: IdMap<ClassJobId, ClassJob>,
    pub class_job_categorys: IdMap<ClassJobCategoryId, ClassJobCategory>,
    pub base_params: IdMap<BaseParamId, BaseParam>,
    pub special_shops: IdMap<SpecialShopId, SpecialShop>,
    pub leves: IdMap<LeveId, Leve>,
    pub leve_reward_items: IdMap<LeveRewardItemId, LeveRewardItem>,
    pub leve_reward_item_groups: IdMap<LeveRewardItemGroupId, LeveRewardItemGroup>,
    pub e_npc_residents: IdMap<ENpcResidentId, ENpcResident>,
    pub gil_shops: IdMap<GilShopId, GilShop>,
    pub gil_shop_items: IdMap<GilShopId, Vec<GilShopItem>>,
    /// Which NPCs offer each gil shop, resolved at pack-generation time.
    ///
    /// The game models this the other way round: `ENpcBase.ENpcData` lists the
    /// things an NPC offers, and a shop is reachable from that list directly,
    /// through a `TopicSelect` menu, or through a `PreHandler` that points at
    /// one. Answering "who sells this?" from the raw sheets therefore means
    /// scanning all ~60k NPCs' 32-slot data arrays on every lookup, and it
    /// forced `ENpcBase`, `TopicSelect` and `PreHandler` into the shipped pack
    /// — `ENpcBase` alone was ~34% of its decoded size, for this one query.
    ///
    /// The reverse index is built once in `csv_to_rkyv` and the three source
    /// sheets are dropped. Values are the ids of NPCs that have an
    /// `ENpcResident` row (the ones that can actually be displayed), sorted
    /// ascending so render order is stable between SSR and hydration.
    pub gil_shop_npcs: IdMap<GilShopId, Vec<ENpcResidentId>>,
    /// Which NPCs offer each special shop (currency and item exchanges), built
    /// the same way as [`Data::gil_shop_npcs`] and by the same walk. Special
    /// shops sit behind two more kinds of handler than gil shops do: the
    /// tabbed scrip/tomestone exchanges are `InclusionShop`s (category ->
    /// series -> special shop), and a few dozen sit in a `CustomTalk` script's
    /// arguments or nested handlers. See `csv_to_rkyv::ShopRoutes`.
    pub special_shop_npcs: IdMap<SpecialShopId, Vec<ENpcResidentId>>,
    /// Which NPCs run each collectables shop. The material exchanges reference
    /// their shop from an NPC data slot like any other; the scrip turn-in
    /// counters (Collectable Appraisers) are all one `CustomTalk` script, so
    /// they are attributed to every `RewardType = 1` shop by rule.
    pub collectables_shop_npcs: IdMap<CollectablesShopId, Vec<ENpcResidentId>>,
    pub item_search_categorys: IdMap<ItemSearchCategoryId, ItemSearchCategory>,
    pub item_ui_categorys: IdMap<ItemUiCategoryId, ItemUiCategory>,
    pub item_sort_categorys: IdMap<ItemSortCategoryId, ItemSortCategory>,
    pub company_craft_sequences: IdMap<CompanyCraftSequenceId, CompanyCraftSequence>,
    pub company_craft_parts: IdMap<CompanyCraftPartId, CompanyCraftPart>,
    pub company_craft_processs: IdMap<CompanyCraftProcessId, CompanyCraftProcess>,
    pub company_craft_supply_items: IdMap<CompanyCraftSupplyItemId, CompanyCraftSupplyItem>,
    pub company_craft_draft_categorys:
        IdMap<CompanyCraftDraftCategoryId, CompanyCraftDraftCategory>,
    pub company_craft_types: IdMap<CompanyCraftTypeId, CompanyCraftType>,
    pub company_craft_drafts: IdMap<CompanyCraftDraftId, CompanyCraftDraft>,
    pub retainer_tasks: IdMap<RetainerTaskId, RetainerTask>,
    pub retainer_task_normals: IdMap<RetainerTaskNormalId, RetainerTaskNormal>,
    pub recipe_level_tables: IdMap<RecipeLevelTableId, RecipeLevelTable>,
    pub collectables_shops: IdMap<CollectablesShopId, CollectablesShop>,
    pub collectables_shop_items: IdMap<CollectablesShopItemId, Vec<CollectablesShopItem>>,
    pub collectables_shop_reward_scrips:
        IdMap<CollectablesShopRewardScripId, CollectablesShopRewardScrip>,
    pub craft_leves: IdMap<CraftLeveId, CraftLeve>,
    pub place_names: IdMap<PlaceNameId, PlaceName>,
    pub maps: IdMap<MapId, Map>,
    pub territory_types: IdMap<TerritoryTypeId, TerritoryType>,
    /// Placements of the NPCs the app can show: gil-shop vendors, exchange
    /// and collectables NPCs, and leve issuers. Sorted by (territory, x, y)
    /// so render order is stable between SSR and hydration.
    pub npc_placements: IdMap<ENpcResidentId, Vec<NpcPlacement>>,
    /// Which NPCs offer each leve, from Teamcraft's hand-kept levemete table
    /// (`data/npc-locations/leve-issuers.json`). `Leve.LevelLevemete` is the
    /// *delivery* NPC, not the issuer, so this cannot be derived from sheets.
    pub leve_issuers: IdMap<LeveId, Vec<ENpcResidentId>>,
}

impl HasId for Item {
    type Id = ItemId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for RecipeLevelTable {
    type Id = RecipeLevelTableId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CollectablesShop {
    type Id = CollectablesShopId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CollectablesShopItem {
    type Id = CollectablesShopItemId;
    fn get_id(&self) -> Self::Id {
        CollectablesShopItemId(self.key_id.0)
    }
}
impl HasId for CollectablesShopRewardScrip {
    type Id = CollectablesShopRewardScripId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CraftLeve {
    type Id = CraftLeveId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for RetainerTask {
    type Id = RetainerTaskId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for RetainerTaskNormal {
    type Id = RetainerTaskNormalId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for Recipe {
    type Id = RecipeId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ClassJob {
    type Id = ClassJobId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ClassJobCategory {
    type Id = ClassJobCategoryId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for BaseParam {
    type Id = BaseParamId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for SpecialShop {
    type Id = SpecialShopId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for Leve {
    type Id = LeveId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for LeveRewardItem {
    type Id = LeveRewardItemId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for LeveRewardItemGroup {
    type Id = LeveRewardItemGroupId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ENpcBase {
    type Id = ENpcBaseId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ENpcResident {
    type Id = ENpcResidentId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for GilShop {
    type Id = GilShopId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for TopicSelect {
    type Id = TopicSelectId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for PreHandler {
    type Id = PreHandlerId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ItemSearchCategory {
    type Id = ItemSearchCategoryId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ItemUiCategory {
    type Id = ItemUiCategoryId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for ItemSortCategory {
    type Id = ItemSortCategoryId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftSequence {
    type Id = CompanyCraftSequenceId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftPart {
    type Id = CompanyCraftPartId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftProcess {
    type Id = CompanyCraftProcessId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftSupplyItem {
    type Id = CompanyCraftSupplyItemId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftDraftCategory {
    type Id = CompanyCraftDraftCategoryId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftType {
    type Id = CompanyCraftTypeId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for CompanyCraftDraft {
    type Id = CompanyCraftDraftId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for PlaceName {
    type Id = PlaceNameId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for Map {
    type Id = MapId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}
impl HasId for TerritoryType {
    type Id = TerritoryTypeId;
    fn get_id(&self) -> Self::Id {
        self.key_id
    }
}

fn ok_or_default<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: Deserialize<'de> + Default,
    D: Deserializer<'de>,
{
    Ok(T::deserialize(deserializer).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_shop_entries_skip_empty_slots_and_keep_free_trades() {
        let mut shop = SpecialShop {
            key_id: SpecialShopId(1),
            name: String::new(),
            item: vec![0; 60],
            item_receive_0: vec![0; 60],
            count_receive_0: vec![0; 60],
            item_receive_1: vec![0; 60],
            count_receive_1: vec![0; 60],
            item_cost_0: vec![0; 60],
            count_cost_0: vec![0; 60],
            item_cost_1: vec![0; 60],
            count_cost_1: vec![0; 60],
            item_cost_2: vec![0; 60],
            count_cost_2: vec![0; 60],
        };
        // slot 0: two items received for two costs; slot 2: one item for nothing
        shop.item_receive_0[0] = 100;
        shop.count_receive_0[0] = 3;
        shop.item_receive_1[0] = 101;
        shop.count_receive_1[0] = 1;
        shop.item_cost_0[0] = 33913;
        shop.count_cost_0[0] = 250;
        shop.item_cost_2[0] = 5;
        shop.count_cost_2[0] = 9;
        shop.item_receive_0[2] = 102;
        shop.count_receive_0[2] = 1;
        // a cost with nothing received is not a trade
        shop.item_cost_0[3] = 7;
        shop.count_cost_0[3] = 1;
        let entries: Vec<_> = shop.entries().collect();
        assert_eq!(
            entries,
            vec![
                SpecialShopEntry {
                    slot: 0,
                    receive: vec![(ItemId(100), 3), (ItemId(101), 1)],
                    cost: vec![(ItemId(33913), 250), (ItemId(5), 9)],
                },
                SpecialShopEntry {
                    slot: 2,
                    receive: vec![(ItemId(102), 1)],
                    cost: vec![],
                },
            ]
        );
        assert_eq!(scrip_item(2), Some(ItemId(33913)));
        assert_eq!(scrip_item(7), Some(ItemId(41785)));
        assert_eq!(scrip_item(0), None);
    }

    fn new_gridania() -> Map {
        Map {
            key_id: MapId(2),
            id: "f1t1/00".into(),
            size_factor: 200,
            place_name_region: 23,
            place_name: 52,
            place_name_sub: 0,
            territory_type: 132,
            offset_x: 0,
            offset_y: 0,
        }
    }

    #[test]
    fn map_coordinate_matches_the_level_sheet() {
        // Gontrant's Level row (1140471) in New Gridania: world X 25.04,
        // Z 108.11, which the game shows as X 11.8, Y 13.4.
        let map = new_gridania();
        let x = map_coordinate(25.04, map.size_factor, map.offset_x);
        let y = map_coordinate(108.11, map.size_factor, map.offset_y);
        assert!((x - 11.75).abs() < 0.05, "{x}");
        assert!((y - 13.41).abs() < 0.05, "{y}");
    }

    #[test]
    fn fraction_spans_the_image_for_any_scale() {
        // Coordinate 1 is the image's left/top edge; the far edge is
        // 41 / (scale / 100) + 1, i.e. 42 on a field map and 21.5 in a city.
        let city = new_gridania();
        assert!((city.fraction(1.0)).abs() < 1e-6);
        assert!((city.fraction(21.5) - 1.0).abs() < 1e-6);
        let field = Map {
            size_factor: 100,
            ..new_gridania()
        };
        assert!((field.fraction(42.0) - 1.0).abs() < 1e-6);
        assert!((field.fraction(21.5) - 0.5).abs() < 1e-6);
    }
}
