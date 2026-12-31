//! One signed-in account with something on every private page.
//!
//! Compile-gated behind `test-auth` like [`super::test_fixtures`], so none of
//! this is in a production binary. `/test/login` gives an empty account, which
//! is right for asserting behaviour and useless for judging a page: retainers,
//! gil history, shared lists, groups and the inbox all collapse to an empty
//! state. This fills them through the calls the website, the plug-in and the
//! alert workers use, so a page sees rows the real code would have written.
//!
//! The account sells on the market, so the server must have been started with
//! `ULTROS_TEST_MARKET_ISOLATION=true`, as for the market fixtures. Prices are
//! set from whatever the local market is asking.
use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, ensure};
use axum::{
    Router,
    extract::{Query, State},
    response::Redirect,
    routing::get,
};
use axum_extra::extract::PrivateCookieJar;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter,
    QueryOrder, Set, Statement,
};
use serde::Deserialize;
use serde_json::json;
use ultros_api_types::{
    gil::{GilCategory, GilEventUpload, GilSnapshotUpload, GilSyncBatch, ObservedRetainerGil},
    list::{ListActivityKind, ListPermission},
    plugin::{
        CreatePairing, ListingCapture, ObserveCharacter, ObservedRetainer, PrivateListing,
        RegisterRetainers, SCOPES,
    },
    world::World,
    world_helper::{AnyResult, AnySelector},
};
use ultros_db::{
    NewMarketTriggerAlert, UltrosDb,
    entity::{active_listing, alert_event, list_activity, retainer, retainer_city},
    group_roles::RoleSyncPlan,
    plugin::{PluginKeys, PluginPrincipal},
};
use ultros_list_doc::{CraftMode, RowKey, TargetKey};

use super::{
    error::WebError,
    oauth::{AuthUserCache, test_auth},
    state::WebState,
};
use crate::alerts::{market_trigger_tracker as triggers, price_alert_tracker as prices};

mod cast;
use cast::*;

/// Rows this module may remove again. Nothing else carries the prefix.
const LISTING_PREFIX: &str = "demo-account-";

#[derive(Deserialize)]
struct Visit {
    #[serde(default = "front_page")]
    redirect: String,
    #[serde(default)]
    world: Option<String>,
    /// `keep=1` signs in to the account as it was left.
    #[serde(default)]
    keep: Option<u8>,
}

fn front_page() -> String {
    "/".into()
}

pub(super) fn routes() -> Router<WebState> {
    Router::new().route("/test/demo", get(visit))
}

/// `GET /test/demo?redirect=/retainers/listings` — build the account again and
/// sign this browser in to it.
async fn visit(
    cookies: PrivateCookieJar,
    State(state): State<WebState>,
    State(cache): State<AuthUserCache>,
    Query(visit): Query<Visit>,
) -> Result<(PrivateCookieJar, Redirect), WebError> {
    let known = state.db.get_discord_user(OWNER as u64).await?.is_some();
    if !(known && visit.keep == Some(1)) {
        if !crate::test_market_isolation::enabled() {
            return Err(WebError::from(anyhow!(
                "The demo account needs {}=true at startup",
                crate::test_market_isolation::ENV
            )));
        }
        build(&state, visit.world.as_deref().unwrap_or("Gilgamesh")).await?;
    }
    test_auth::test_login(
        cookies,
        State(state.db.clone()),
        State(cache),
        Query(test_auth::TestLoginParams {
            user_id: OWNER as u64,
            username: OWNER_NAME.into(),
            redirect: visit.redirect,
        }),
    )
    .await
}

struct Demo<'a> {
    db: &'a UltrosDb,
    now: DateTime<Utc>,
    home: World,
    away: World,
    items: BTreeMap<&'static str, i32>,
}

async fn build(state: &WebState, world: &str) -> Result<()> {
    let helper = &state.world_helper;
    let Some(found @ AnyResult::World(home)) = helper.lookup_world_by_name(world) else {
        return Err(anyhow!("No world called {world}"));
    };
    let away = helper
        .get_datacenters(&found)
        .into_iter()
        .flat_map(|center| &center.worlds)
        .find(|other| other.id != home.id)
        .context("The demo needs a second world in the data center")?;
    let demo = Demo {
        db: &state.db,
        now: Utc::now(),
        home: home.clone(),
        away: away.clone(),
        items: catalogue()?,
    };
    demo.clear().await?;
    for (id, name) in [(OWNER, OWNER_NAME)].iter().chain(&FRIENDS) {
        demo.db
            .get_or_create_discord_user(*id as u64, name.to_string())
            .await?;
    }
    demo.retainers().await?;
    demo.purchases().await?;
    let groups = demo.groups().await?;
    let lists = demo.lists(groups).await?;
    demo.alerts(lists).await
}

fn catalogue() -> Result<BTreeMap<&'static str, i32>> {
    let mut wanted: BTreeMap<&str, i32> = every_item().map(|name| (name, 0)).collect();
    for item in xiv_gen_db::data().items.values() {
        if let Some(id) = wanted.get_mut(item.name.as_str()) {
            *id = item.key_id.0;
        }
    }
    for (name, id) in &wanted {
        ensure!(*id > 0, "{name} is not in the game data");
    }
    Ok(wanted)
}

fn recipe_for(item: i32) -> Option<i32> {
    let recipes = xiv_gen_db::data().recipes.values();
    recipes
        .filter(|recipe| recipe.item_result == item)
        .map(|recipe| recipe.key_id.0)
        .min()
}

/// A game client identifies everything by a number. These are hashed again
/// before they are stored, so they only have to differ from each other.
fn game_id(kind: &str, name: &str) -> String {
    let seed = kind.bytes().chain(name.bytes()).fold(1, |sum: u64, byte| {
        sum.wrapping_mul(257).wrapping_add(u64::from(byte))
    });
    seed.to_string()
}

/// Repeatable variety, so two screenshots of one build differ only where the
/// page did.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn between(&mut self, low: i64, high: i64) -> i64 {
        low + (self.next() % (high - low + 1) as u64) as i64
    }
    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.next() as usize % from.len()]
    }
}

impl Stance {
    /// Our price beside a competitor's. Never a tie unless one was asked for,
    /// and never below the one gil floor.
    fn price(self, floor: i32) -> i32 {
        let shifted = |percent: i32| (i64::from(floor) * i64::from(percent) / 100) as i32;
        match self {
            Stance::Under(percent) => shifted(100 - percent).min(floor - 1).max(1),
            Stance::Tied => floor,
            Stance::Over(percent) => shifted(100 + percent).max(floor + 1),
        }
    }
}

impl Demo<'_> {
    fn id(&self, item: &str) -> i32 {
        self.items.get(item).copied().unwrap_or_default()
    }

    async fn sql(&self, sql: &str, values: Vec<sea_orm::Value>) -> Result<()> {
        self.db
            .get_connection()
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                values,
            ))
            .await?;
        Ok(())
    }

    /// Remove the previous build. Accounts go through the real deletion path;
    /// it keeps public market rows, so ours are matched by their own prefix.
    async fn clear(&self) -> Result<()> {
        let company = (0..COMPANY_NAMES.len() as i64).map(|n| COMPANY + n);
        for id in [OWNER, MIKA, ORSA, TOBIN].into_iter().chain(company) {
            if self.db.get_discord_user(id as u64).await?.is_some() {
                self.db.delete_discord_user(id).await?;
            }
        }
        let like = format!("{LISTING_PREFIX}%");
        self.sql(
            "DELETE FROM active_listing WHERE listing_id LIKE $1",
            vec![like.into()],
        )
        .await?;
        // Pairing twice per build would otherwise trip the approval limit on
        // the fifth rebuild in ten minutes.
        self.sql(
            "DELETE FROM plugin_rate_limit WHERE key IN ($1, $2)",
            vec![
                format!("approval:{OWNER}").into(),
                format!("approval-page:{OWNER}").into(),
            ],
        )
        .await
    }

    /// Approve a game client the way the browser does, then use its session.
    async fn pair(
        &self,
        keys: &PluginKeys,
        label: &str,
        scopes: Vec<String>,
    ) -> Result<PluginPrincipal> {
        let address = format!("demo-{}", self.now.timestamp_micros());
        let request = CreatePairing {
            label: label.into(),
            scopes,
            previous_device: None,
        };
        let (device, code, _) = self
            .db
            .create_plugin_pairing(keys, &request, &address, None)
            .await?;
        let (cookie, csrf) = self.db.create_plugin_approval(OWNER).await?;
        let chosen = self
            .db
            .select_plugin_pairing(keys, OWNER, &cookie, &csrf, &code, &address)
            .await?;
        self.db
            .approve_plugin_pairing(
                OWNER,
                &cookie,
                &chosen.csrf,
                &chosen.nonce,
                &chosen.scopes,
                false,
            )
            .await?;
        let tokens = self.db.poll_plugin_pairing(&device).await?;
        Ok(self.db.authenticate_plugin(&tokens.access_token).await?)
    }

    async fn retainers(&self) -> Result<()> {
        // Private to this module: game ids below are invented, so they must
        // never share a fingerprint with a real client on the same database.
        let keys = PluginKeys::new(&[61; 32], &[62; 32], "http://demo.localhost")?;
        let everything = SCOPES.iter().map(|(scope, _)| scope.to_string()).collect();
        let desktop = self.pair(&keys, "Gaming PC", everything).await?;
        let handheld = ["lists:read", "lists:write"].map(String::from).to_vec();
        self.pair(&keys, "Steam Deck", handheld).await?;

        let city = self.city().await?;
        let stamp = self.now.timestamp();
        for (index, person) in PEOPLE.iter().enumerate() {
            let world = if person.away { &self.away } else { &self.home };
            let content_id = game_id("character", person.name.0);
            let request = RegisterRetainers {
                operation_id: format!("demo-register-{index}-{stamp}"),
                character: ObserveCharacter {
                    content_id: content_id.clone(),
                    name: format!("{} {}", person.name.0, person.name.1),
                    home_world: world.id,
                    retainers: person
                        .shops
                        .iter()
                        .enumerate()
                        .map(|(order, shop)| ObservedRetainer {
                            content_id: game_id("retainer", shop.name),
                            name: shop.name.into(),
                            city: Some(city),
                            game_order: Some(order as u8),
                            available: Some(true),
                        })
                        .collect(),
                },
            };
            let roster = self
                .db
                .register_plugin_retainers(&desktop, &keys, &request)
                .await?;
            let known = roster
                .iter()
                .find(|character| character.name == request.character.name)
                .context("The plug-in did not register the demo character")?;
            for shop in person.shops {
                let seen = known
                    .retainers
                    .iter()
                    .find(|retainer| retainer.name == shop.name)
                    .context("The plug-in did not register a demo retainer")?;
                let public = seen
                    .public_retainer_id
                    .context("A demo retainer has no market record")?;
                self.sell(public, world, shop.stock).await?;
                if shop.name == PRIVATE_SHOP {
                    let capture = ListingCapture {
                        capture_id: format!("demo-capture-{stamp}"),
                        base_revision: seen.revision,
                        capture_epoch: known.capture_epoch,
                        observed_at: self.now - Duration::minutes(4),
                        complete: true,
                        listings: PRIVATE_STOCK
                            .iter()
                            .enumerate()
                            .map(|(slot, (item, hq, quantity, price))| PrivateListing {
                                slot: slot as u8,
                                item_id: self.id(item),
                                hq: *hq,
                                quantity: *quantity,
                                unit_price: *price,
                            })
                            .collect(),
                    };
                    self.db
                        .upload_plugin_listings(&desktop, seen.id.parse()?, &capture)
                        .await?;
                }
            }
            self.wallet(&desktop, &keys, &content_id, person, world, index as u64)
                .await?;
        }
        self.website_characters(city).await
    }

    /// City 0 stands for "unknown", which the plug-in never reports.
    async fn city(&self) -> Result<i32> {
        Ok(retainer_city::Entity::find()
            .filter(retainer_city::Column::Id.gt(0))
            .order_by_asc(retainer_city::Column::Id)
            .one(self.db.get_connection())
            .await?
            .context("Retainer cities are not initialized")?
            .id)
    }

    /// Characters claimed on the website, and a retainer added there by name.
    async fn website_characters(&self, city: i32) -> Result<()> {
        // Lodestone ids are positive; these cannot belong to a player.
        const FIRST_CHARACTER: i32 = -7_100;
        let main = &PEOPLE[0];
        let claimed = self
            .db
            .insert_character(FIRST_CHARACTER, main.name.0, main.name.1, self.home.id)
            .await?;
        self.db.create_owned_character(OWNER, claimed.id).await?;
        for (owned, retainer) in self
            .db
            .get_owned_retainers(OWNER as u64, OWNER_NAME.into())
            .await?
        {
            let mine = retainer.is_some_and(|r| main.shops.iter().any(|s| s.name == r.name));
            if mine {
                self.db
                    .assign_retainer_character(OWNER, owned.id, Some(claimed.id))
                    .await?;
            }
        }
        let loose = self.retainer(UNASSIGNED.name, &self.home, city).await?;
        self.sell(loose, &self.home, UNASSIGNED.stock).await?;
        self.db
            .register_retainer(loose, OWNER as u64, OWNER_NAME.into())
            .await?;
        Ok(())
    }

    async fn retainer(&self, name: &str, world: &World, city: i32) -> Result<i32> {
        let db = self.db.get_connection();
        let existing = retainer::Entity::find()
            .filter(retainer::Column::Name.eq(name))
            .filter(retainer::Column::WorldId.eq(world.id))
            .one(db)
            .await?;
        if let Some(existing) = existing {
            return Ok(existing.id);
        }
        let created = retainer::ActiveModel {
            name: Set(name.into()),
            world_id: Set(world.id),
            retainer_city_id: Set(city),
            ..Default::default()
        };
        Ok(created.insert(db).await?.id)
    }

    /// Put a retainer's stock on the public market, priced against whoever is
    /// already selling. HQ competes with HQ; NQ competes with either.
    async fn sell(&self, seller: i32, world: &World, stock: &[Stock]) -> Result<()> {
        for (slot, stock) in stock.iter().enumerate() {
            let item = self.id(stock.item);
            let floor = self
                .db
                .get_connection()
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT min(price_per_unit) AS floor FROM active_listing
                     WHERE world_id=$1 AND item_id=$2 AND (hq OR NOT $3)
                     AND coalesce(listing_id,'') NOT LIKE $4",
                    [
                        world.id.into(),
                        item.into(),
                        stock.hq.into(),
                        format!("{LISTING_PREFIX}%").into(),
                    ],
                ))
                .await?
                .and_then(|row| row.try_get::<Option<i32>>("", "floor").ok().flatten())
                .filter(|price| *price > 1);
            let floor = match floor {
                Some(floor) => floor,
                None => self.compete(item, world, stock).await?,
            };
            let age = Duration::minutes(35 + (slot as i64 * 197 + i64::from(seller)) % 4_000);
            self.list_item(seller, world, stock, stock.stance.price(floor), age)
                .await?;
        }
        Ok(())
    }

    /// An empty local market has nobody to be undercut by. Give it a few.
    async fn compete(&self, item: i32, world: &World, stock: &Stock) -> Result<i32> {
        let city = self.city().await?;
        for (index, name) in RIVALS.iter().enumerate() {
            let rival = self.retainer(name, world, city).await?;
            let price = stock.price + stock.price * index as i32 / 9;
            let quantity = (stock.quantity / (index as i32 + 1)).max(1);
            let theirs = Stock { quantity, ..*stock };
            let age = Duration::minutes(11 + (i64::from(item) * 7 + index as i64 * 90) % 900);
            self.list_item(rival, world, &theirs, price, age).await?;
        }
        Ok(stock.price)
    }

    async fn list_item(
        &self,
        seller: i32,
        world: &World,
        stock: &Stock,
        price: i32,
        age: Duration,
    ) -> Result<()> {
        let quality = if stock.hq { "hq" } else { "nq" };
        let item = self.id(stock.item);
        active_listing::ActiveModel {
            world_id: Set(world.id),
            item_id: Set(item),
            retainer_id: Set(seller),
            price_per_unit: Set(price),
            quantity: Set(stock.quantity),
            hq: Set(stock.hq),
            timestamp: Set((self.now - age).naive_utc()),
            listing_id: Set(Some(format!("{LISTING_PREFIX}{seller}-{item}-{quality}"))),
            materia: Set(None),
            stain_id: Set(None),
            creator_name: Set(None),
            is_crafted: Set(false),
            on_mannequin: Set(false),
            ..Default::default()
        }
        .insert(self.db.get_connection())
        .await?;
        Ok(())
    }

    /// Four weeks of play: sales every day, busier at weekends, with the
    /// ordinary small costs around them and the odd large purchase.
    async fn wallet(
        &self,
        device: &PluginPrincipal,
        keys: &PluginKeys,
        character: &str,
        person: &Person,
        world: &World,
        seed: u64,
    ) -> Result<()> {
        const DAYS: i64 = 29;
        const BATCH: usize = 200;
        use GilCategory::*;
        let mut dice = Dice(0x5eed + seed);
        let mut events = Vec::new();
        let mut snapshots = Vec::new();
        let selling: Vec<_> = person
            .shops
            .iter()
            .filter(|shop| !shop.stock.is_empty())
            .collect();
        // Walk backwards from today's balances so the last point matches them.
        let mut pocket = person.pocket;
        let mut banks: Vec<i64> = person.shops.iter().map(|shop| shop.gil).collect();
        for day in 0..DAYS {
            let noon = self.now - Duration::days(day);
            snapshots.push(GilSnapshotUpload {
                sales: vec![],
                snapshot_id: format!("demo-snapshot-{seed}-{day}-{}", self.now.timestamp()),
                observed_at: noon - Duration::minutes(3),
                pocket_gil: pocket,
                retainers: Some(
                    person
                        .shops
                        .iter()
                        .zip(&banks)
                        .map(|(shop, gil)| ObservedRetainerGil {
                            content_id: game_id("retainer", shop.name),
                            name: shop.name.into(),
                            gil: *gil,
                        })
                        .collect(),
                ),
            });
            let weekend = matches!(
                chrono::Datelike::weekday(&noon),
                chrono::Weekday::Sat | chrono::Weekday::Sun
            );
            let spare = banks[0] / 3;
            let mut add = |minutes: i64,
                           category: GilCategory,
                           cash: i64,
                           bank: Option<(usize, i64)>,
                           item: Option<&Stock>| {
                let index = events.len();
                // Undo the change to reach the balance before it, but never
                // walk an account below zero.
                let bank = bank.map(|(shop, delta)| (shop, delta.min(banks[shop])));
                let cash = cash.min(pocket);
                if cash == 0 && bank.is_none_or(|(_, delta)| delta == 0) {
                    return;
                }
                pocket -= cash;
                if let Some((shop, delta)) = bank {
                    banks[shop] -= delta;
                }
                events.push(GilEventUpload {
                    event_id: format!("demo-event-{seed}-{index}-{}", self.now.timestamp()),
                    observed_at: noon - Duration::minutes(minutes),
                    category,
                    pocket_delta: cash,
                    retainer_delta: bank.map_or(0, |(_, delta)| delta),
                    retainer_name: bank.map(|(shop, _)| person.shops[shop].name.into()),
                    item_id: item.map(|stock| self.id(stock.item)),
                    hq: item.map(|stock| stock.hq),
                    quantity: item.map(|stock| stock.quantity),
                });
            };
            for sale in 0..dice.between(1, if weekend { 6 } else { 3 }) {
                let shop = *dice.pick(&selling);
                let stock = dice.pick(shop.stock);
                let asked = i64::from(stock.price) * i64::from(stock.quantity);
                let paid = asked * dice.between(86, 104) / 100;
                let index = person
                    .shops
                    .iter()
                    .position(|candidate| candidate.name == shop.name)
                    .unwrap_or_default();
                let when = 40 + sale * 170 + dice.between(0, 120);
                add(
                    when,
                    RetainerSale,
                    0,
                    Some((index, paid * 95 / 100)),
                    Some(stock),
                );
            }
            add(95, Teleport, -dice.between(300, 2_400), None, None);
            if dice.between(0, 2) == 0 {
                add(410, Repair, -dice.between(4_000, 19_000), None, None);
            }
            if dice.between(0, 1) == 0 {
                add(230, QuestDuty, dice.between(9_000, 64_000), None, None);
            }
            if day % 6 == 2 {
                let shelf = dice.pick(&selling).stock;
                let stock = dice.pick(shelf);
                let cost = i64::from(stock.price) * i64::from(stock.quantity.min(20));
                add(520, MarketPurchase, -cost, None, Some(stock));
            }
            if day % 9 == 4 {
                add(610, Meld, -dice.between(30_000, 90_000), None, None);
            }
            if day % 7 == 5 {
                add(700, RetainerTransfer, spare, Some((0, -spare)), None);
            }
            if day == 17 {
                add(760, Trade, 1_500_000, None, None);
            }
        }
        let name = format!("{} {}", person.name.0, person.name.1);
        let stamp = self.now.timestamp();
        let chunks = events.chunks(BATCH).map(<[_]>::to_vec);
        for (index, events) in chunks.enumerate() {
            let batch = GilSyncBatch {
                operation_id: format!("demo-gil-{seed}-{index}-{stamp}"),
                character_content_id: character.into(),
                character_name: name.clone(),
                home_world: world.id,
                gil_epoch: None,
                snapshots: std::mem::take(&mut snapshots),
                events,
            };
            self.db.sync_plugin_gil(device, keys, &batch).await?;
        }
        Ok(())
    }

    async fn purchases(&self) -> Result<()> {
        let buyer = format!("{} {}", PEOPLE[0].name.0, PEOPLE[0].name.1);
        for (item, hq, quantity, price, days) in PURCHASES {
            let sale = universalis::SaleView {
                hq,
                price_per_unit: price,
                quantity,
                timestamp: (self.now - Duration::days(days)).into(),
                on_mannequin: false,
                world_name: None,
                world_id: None,
                buyer_name: buyer.clone(),
                total: price * quantity,
            };
            let item = universalis::ItemId(self.id(item));
            let world = universalis::WorldId(self.home.id);
            self.db.update_sales(vec![sale], item, world).await?;
        }
        Ok(())
    }

    /// One group of each kind: run by hand, mirrored from Discord, belonging to
    /// a friend, and frozen after the bot left.
    async fn groups(&self) -> Result<Groups> {
        let db = self.db;
        let party = db.create_group("Tuesday Static".into(), OWNER).await?.id;
        for (id, name) in FRIENDS {
            db.add_group_member(party, OWNER, id, Some(name.into()))
                .await?;
        }
        let shoppers = db
            .create_group_role(party, OWNER, "Shoppers".into())
            .await?;
        let cooks = db.create_group_role(party, OWNER, "Cooks".into()).await?;
        for (role, member) in [(shoppers.id, MIKA), (shoppers.id, TOBIN), (cooks.id, ORSA)] {
            db.add_group_role_member(party, OWNER, role, member).await?;
        }
        db.create_group_invite(party, OWNER, Some(5)).await?;

        let company = db
            .create_group_from_guild("Lantern Company".into(), OWNER, COMPANY_GUILD, None)
            .await?
            .id;
        let members: Vec<(i64, String)> = COMPANY_NAMES
            .iter()
            .enumerate()
            .map(|(index, name)| (COMPANY + index as i64, name.to_string()))
            .collect();
        let mut plans = Vec::new();
        for (index, (name, range)) in [("Officers", 0..3), ("Crafters", 2..9), ("Members", 0..14)]
            .into_iter()
            .enumerate()
        {
            let role = db
                .import_discord_role(
                    company,
                    OWNER,
                    COMPANY_GUILD + 10 + index as i64,
                    name.into(),
                    index as i32,
                )
                .await?;
            plans.push(RoleSyncPlan {
                role_id: role.id,
                adds: members[range].to_vec(),
                removes: Vec::new(),
            });
        }
        let crafters = plans[1].role_id;
        let revision = db.group_sync_revision(company).await?;
        let summary = db
            .apply_role_sync_from_snapshot(company, plans, revision)
            .await?;
        ensure!(!summary.discarded, "Company changed during demo sync");

        let maps = db.create_group("Orsa’s map party".into(), ORSA).await?.id;
        for id in [OWNER, TOBIN] {
            db.add_group_member(maps, ORSA, id, None).await?;
        }

        let old = db
            .create_group_from_guild("Old Novice Network".into(), OWNER, FROZEN_GUILD, None)
            .await?
            .id;
        db.add_group_member(old, OWNER, TOBIN, None).await?;
        db.freeze_group_for_guild(FROZEN_GUILD, "The bot was removed from the server".into())
            .await?;
        Ok(Groups {
            party,
            crafters,
            maps,
        })
    }

    async fn list(
        &self,
        owner: i64,
        name: &str,
        scope: AnySelector,
        needs: &[Need],
    ) -> Result<i32> {
        let list = self
            .db
            .create_list_for_existing_user(owner as u64, name.into(), Some(scope.into()))
            .await?
            .context("A demo account is missing")?
            .id;
        let rows: Vec<_> = needs
            .iter()
            .map(|need| (RowKey::new(self.id(need.item), need.hq), need))
            .collect();
        self.db
            .edit_list_doc(list, owner, |doc| {
                for (key, need) in &rows {
                    doc.add_row(*key, need.need, need.target)?;
                    if need.have > 0 {
                        doc.set_acquired(key, need.have)?;
                    }
                }
                Ok(())
            })
            .await?;
        Ok(list)
    }

    async fn lists(&self, groups: Groups) -> Result<Lists> {
        let db = self.db;
        let home = AnySelector::World(self.home.id);
        let center = AnySelector::Datacenter(self.home.datacenter_id);
        let food = self
            .list(OWNER, "Raid food for Tuesday", center, &RAID_FOOD)
            .await?;
        db.share_list_with_group(food, OWNER, groups.party, ListPermission::Write)
            .await?;
        db.create_invite(food, OWNER, ListPermission::Read, Some(10))
            .await?;

        let workshop = self.list(OWNER, "Workshop orders", center, &[]).await?;
        let targets = WORKSHOP
            .iter()
            .map(|(item, count, done)| {
                let recipe = recipe_for(self.id(item))
                    .with_context(|| format!("{item} cannot be crafted"))?;
                Ok((TargetKey::new(recipe), *count, *done))
            })
            .collect::<Result<Vec<_>>>()?;
        // Buy one ingredient in and note some stock, so the plan shows a choice.
        let bought = self.id("Claro Walnut Lumber");
        db.edit_list_doc(workshop, OWNER, |doc| {
            for (target, count, done) in &targets {
                doc.add_target(*target, *count)?;
                doc.set_target_completed(target, *done)?;
            }
            doc.set_craft_choice(bought, CraftMode::Buy, None)?;
            doc.set_intermediate_on_hand(bought, 2)
        })
        .await?;
        db.share_list_with_role(workshop, OWNER, groups.crafters, ListPermission::Write)
            .await?;

        self.list(OWNER, "Glade cottage", home, &COTTAGE).await?;
        let restock = self.list(OWNER, "Weekly restock", home, &RESTOCK).await?;
        let glamour = self
            .list(MIKA, "Mika’s glamour board", center, &GLAMOUR)
            .await?;
        db.share_list_with_user(glamour, MIKA, OWNER, ListPermission::Read)
            .await?;
        let maps = self.list(ORSA, "Map night supplies", center, &MAPS).await?;
        db.share_list_with_group(maps, ORSA, groups.maps, ListPermission::Write)
            .await?;

        for (minutes, who, kind, item, message) in [
            (
                2_900,
                (OWNER, OWNER_NAME),
                ListActivityKind::SharedGroup,
                None,
                "Wren shared this list with Tuesday Static",
            ),
            (
                1_480,
                (MIKA, "Mika"),
                ListActivityKind::ItemUpdated,
                Some("Mate Cookie"),
                "Mika updated Mate Cookie",
            ),
            (
                1_466,
                (ORSA, "Orsa"),
                ListActivityKind::ItemAdded,
                Some("Savage Might Materia XII"),
                "Orsa added Savage Might Materia XII",
            ),
            (
                310,
                (TOBIN, "Tobin"),
                ListActivityKind::ItemAcquired,
                Some("Grade 3 Gemdraught of Dexterity"),
                "Tobin got Grade 3 Gemdraught of Dexterity",
            ),
            (
                24,
                (MIKA, "Mika"),
                ListActivityKind::ItemUpdated,
                Some("Moqueca"),
                "Mika updated Moqueca",
            ),
        ] {
            list_activity::ActiveModel {
                list_id: Set(food),
                actor_user_id: Set(who.0),
                actor_username: Set(who.1.into()),
                kind: Set(kind.as_str().into()),
                list_item_id: Set(None),
                item_id: Set(item.map(|item| self.id(item))),
                payload: Set(json!({})),
                message: Set(message.into()),
                created_at: Set((self.now - Duration::minutes(minutes)).into()),
                ..Default::default()
            }
            .insert(db.get_connection())
            .await?;
        }
        Ok(Lists { food, restock })
    }

    async fn alerts(&self, lists: Lists) -> Result<()> {
        let db = self.db;
        let home = serde_json::to_value(AnySelector::World(self.home.id))?;
        let center = serde_json::to_value(AnySelector::Datacenter(self.home.datacenter_id))?;
        let inbox = db
            .get_or_create_inapp_endpoint(OWNER, "Ultros inbox")
            .await?;
        let message = db
            .get_or_create_dm_endpoint(OWNER, "Discord messages")
            .await?;
        let channel = db
            .get_or_create_channel_endpoint(
                OWNER,
                COMPANY_GUILD + 50,
                "Lantern Company market",
                Some("market-watch"),
                Some(COMPANY_GUILD),
                Some("Lantern Company"),
            )
            .await?;
        let broken = db
            .get_or_create_channel_endpoint(
                OWNER,
                FROZEN_GUILD + 50,
                "Old server",
                Some("deals"),
                Some(FROZEN_GUILD),
                Some("Old Novice Network"),
            )
            .await?;
        db.disable_endpoint_for_delivery_failure(broken, "Ultros can no longer see this channel")
            .await?;

        let mut below = Vec::new();
        for (item, world, price, hq) in [
            ("Iron Ingot", &home, 90, false),
            ("Courtly Lover's Hairpin of Aiming", &center, 210_000, true),
            ("General-purpose Jet Black Dye", &center, 380_000, false),
        ] {
            let alert = db
                .create_threshold_alert_without_endpoint(
                    OWNER,
                    self.id(item),
                    world.clone(),
                    price,
                    hq,
                    3_600,
                )
                .await?
                .id;
            db.set_alert_rules(OWNER, alert, &[inbox, message]).await?;
            below.push(alert);
        }
        db.set_alert_enabled(OWNER, below[2], false).await?;
        let (here, with_broken) = ([inbox], [inbox, broken]);
        let trigger = |item: &str, endpoints| NewMarketTriggerAlert {
            owner: OWNER,
            item_id: self.id(item),
            world_selector_json: center.clone(),
            hq_only: false,
            cooldown_seconds: 21_600,
            endpoint_ids: endpoints,
        };
        let dip = db
            .create_below_median_alert(trigger("Levinchrome Aethersand", &here), 30)
            .await?
            .0
            .id;
        let stock = db
            .create_back_in_stock_alert(trigger("Wind-up Airship", &with_broken))
            .await?
            .0
            .id;
        let undercut = db
            .create_retainer_undercut_alert(OWNER, 0, 900, &[inbox, message])
            .await?
            .0
            .id;
        let sold = db
            .create_retainer_sale_alert(OWNER, 900, &[inbox, channel])
            .await?
            .0
            .id;
        let list = db
            .create_list_update_alert(OWNER, lists.food, 300, &[inbox])
            .await?
            .id;
        db.create_list_threshold_alert(OWNER, lists.restock, 3_600, &[inbox])
            .await?;

        // Worded by the workers' own formatters where those are public.
        let page = |item: &str| format!("/item/{}/{}", self.home.name, self.id(item));
        let shops = || String::from("/retainers/undercuts");
        let ledger = || String::from("/retainers/listings");
        let price = |item: &str, now, limit| {
            prices::format_threshold_alert_message(item, now, limit, &page(item))
        };
        let restocked = |item: &str, price, quantity| {
            triggers::format_back_in_stock_message(
                item,
                &self.home.name,
                price,
                quantity,
                false,
                &page(item),
            )
        };
        let own = |title: &str, body: &str| (title.to_string(), body.to_string());
        let fired = [
            (
                12,
                undercut,
                "Moqueca",
                None,
                own(
                    "Retainer undercut",
                    "Your retainers Saltmarsh have been undercut on 3 items: Moqueca, Caramel Popcorn, Grade 3 Gemdraught of Dexterity",
                ),
                shops(),
                Fate::Unread,
            ),
            (
                96,
                sold,
                "Glade Bookshelf",
                None,
                own(
                    "Retainer sale: Glade Bookshelf",
                    "Your retainer Quillfeather sold 1× Glade Bookshelf for 24,000 gil each (24,000 gil total).",
                ),
                ledger(),
                Fate::Unread,
            ),
            (
                240,
                below[0],
                "Iron Ingot",
                Some(82),
                price("Iron Ingot", 82, 90),
                page("Iron Ingot"),
                Fate::Unread,
            ),
            (
                311,
                list,
                "Grade 3 Gemdraught of Dexterity",
                None,
                own(
                    "List updated: Raid food for Tuesday",
                    "Tobin got Grade 3 Gemdraught of Dexterity",
                ),
                format!("/list/{}", lists.food),
                Fate::Read,
            ),
            (
                1_500,
                sold,
                "Mate Cookie",
                None,
                own(
                    "Retainer sales: 4 sales",
                    "Your retainers made 4 sales for 318,440 gil: 99× Mate Cookie (HQ) for 51,480 gil (Saltmarsh), 1× Wind-up Airship for 134,400 gil (Quillfeather), 10× Savage Might Materia XII for 98,000 gil (Ollieander), 99× Silk Thread for 7,425 gil (Thimblewick).",
                ),
                ledger(),
                Fate::Read,
            ),
            (
                2_050,
                stock,
                "Wind-up Airship",
                None,
                restocked("Wind-up Airship", 139_000, 1),
                page("Wind-up Airship"),
                Fate::Failed,
            ),
            (
                4_400,
                dip,
                "Levinchrome Aethersand",
                Some(540),
                own(
                    "📉 Levinchrome Aethersand at 540 gil (41% below median)",
                    "30-day median (Aether, NQ): 915 gil from 212 sales",
                ),
                page("Levinchrome Aethersand"),
                Fate::Read,
            ),
            (
                7_300,
                below[1],
                "Courtly Lover's Hairpin of Aiming",
                Some(205_000),
                price("Courtly Lover's Hairpin of Aiming", 205_000, 210_000),
                page("Courtly Lover's Hairpin of Aiming"),
                Fate::Read,
            ),
            (
                11_800,
                undercut,
                "Glade Canopy Bed",
                None,
                own(
                    "Retainer undercut",
                    "Your retainers Quillfeather have been undercut on Glade Canopy Bed",
                ),
                shops(),
                Fate::Read,
            ),
        ];
        // Oldest first: the inbox pages by id.
        for (minutes, alert, item, matched, (title, body), link, fate) in fired.into_iter().rev() {
            let when = self.now - Duration::minutes(minutes);
            alert_event::ActiveModel {
                alert_id: Set(alert),
                fired_at: Set(when.into()),
                item_id: Set(self.id(item)),
                matched_listing_id: Set(None),
                matched_price: Set(matched),
                delivered: Set(!matches!(fate, Fate::Failed)),
                accepted_at: Set(Some(when.into())),
                pending_destinations: Set(0),
                delivery_error: Set(matches!(fate, Fate::Failed)
                    .then(|| "Ultros can no longer see this channel".into())),
                read_at: Set(
                    (!matches!(fate, Fate::Unread)).then(|| (when + Duration::minutes(20)).into())
                ),
                title: Set(Some(title)),
                body: Set(Some(body)),
                click_url: Set(Some(link)),
                ..Default::default()
            }
            .insert(db.get_connection())
            .await?;
        }
        Ok(())
    }
}

struct Groups {
    party: i32,
    crafters: i32,
    maps: i32,
}

struct Lists {
    food: i32,
    restock: i32,
}

enum Fate {
    Unread,
    Read,
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game-data bump can rename an item. Find out here, not in a browser.
    #[test]
    fn every_demo_item_can_be_sold_and_every_order_crafted() {
        let items = catalogue().unwrap();
        for (name, id) in &items {
            let item = &xiv_gen_db::data().items[&xiv_gen::ItemId(*id)];
            assert!(item.item_search_category > 0, "{name} is not marketable");
        }
        for (name, ..) in WORKSHOP {
            assert!(recipe_for(items[name]).is_some(), "{name} has no recipe");
        }
    }

    #[test]
    fn stances_land_on_the_side_they_name() {
        for floor in [2, 9, 180, 510_000] {
            assert!(Stance::Under(1).price(floor) < floor);
            assert_eq!(Stance::Tied.price(floor), floor);
            assert!(Stance::Over(1).price(floor) > floor);
        }
        assert_eq!(Stance::Under(40).price(1), 1);
    }

    #[test]
    fn balances_repeat_for_the_same_seed() {
        let roll = |seed| {
            let mut dice = Dice(seed);
            [(); 8].map(|_| dice.between(-5, 5))
        };
        assert_eq!(roll(1), roll(1));
        assert_ne!(roll(1), roll(2));
        assert!(roll(3).iter().all(|n| (-5..=5).contains(n)));
    }
}
