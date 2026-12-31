//! Market references are independent of the amounts used to compute profit.
//! A recipe may earn a projected revenue on a different world, a leve buys
//! a batch, and a collectable has no listing of its own.
use super::*;
use report::{Market, Subject};
use std::sync::Arc;
use ultros_app::{i18n::Locale, recipe_report::RecipeQuote};
use ultros_grid_core::metrics::{GridValue, MetricFilters, ValueExtractor};

/// Only expose the full research menu when requested or when a URL uses it.
pub(super) fn expanded(q: &Query) -> bool {
    q.get("research") == "1"
        || q.get("metrics").split(',').any(|key| shared(q, key))
        || shared(q, q.get("rank"))
        || shared(q, q.get("field"))
        || q.get("gf").contains("market-")
            && serde_json::from_str::<MetricFilters>(q.get("gf"))
                .is_ok_and(|rules| rules.keys().any(|key| shared(q, key)))
}

/// All trades owns the existing Listings key so totals, price comparisons
/// and their filters cannot mix a periodic market report with a newer quote.
pub(super) fn shared(q: &Query, id: &str) -> bool {
    id.starts_with("market-") && !(id == "market-alive" && flips::full(q))
}

pub(super) fn days(q: &Query, tool: &str) -> u16 {
    q.get("window")
        .parse()
        .unwrap_or(if tool == "trends" { 30 } else { 7 })
}

#[derive(Clone)]
pub(super) struct Scan {
    query: Query,
    pub rules: MetricFilters,
    pub snapshot: Option<Arc<Market>>,
    pub export: bool,
    /// Keep the amounts behind the text, for sorting in the browser.
    pub board: bool,
    /// Print only these of the columns in view, or all of them when empty.
    pub only: Vec<String>,
    world: i32,
    pub locale: Locale,
    pub data: &'static xiv_gen::Data,
}

impl std::ops::Deref for Scan {
    type Target = Query;
    fn deref(&self) -> &Query {
        &self.query
    }
}

impl Scan {
    /// A view that needs no market feeds.
    #[cfg(test)]
    pub(super) fn plain(query: Query) -> Self {
        Self {
            query,
            rules: MetricFilters::new(),
            snapshot: None,
            export: false,
            board: false,
            only: Vec::new(),
            world: 63,
            locale: Locale::en,
            data: xiv_gen_db::data(),
        }
    }

    pub(super) async fn load(
        state: &WebState,
        q: &Query,
        tool: &str,
        world: &str,
        window: ResultWindow,
        locale: Locale,
    ) -> Option<Self> {
        let rules: MetricFilters = match q.get("gf") {
            "" => Default::default(),
            raw => serde_json::from_str(raw).ok()?,
        };
        let export = matches!(window, ResultWindow::Export);
        let keys = q
            .get("metrics")
            .split(',')
            .chain([q.get("rank")])
            .chain(rules.keys().map(String::as_str))
            .filter(|key| shared(q, key) && !(export && traces::is_chart(key)))
            .collect::<Vec<_>>();
        // Acquire and release the feed permit before entering the analyzer's
        // own work queue. This also lets the recipe scan reuse these windows.
        let snapshot = if keys.is_empty() {
            None
        } else {
            let scope = signals::market_name(state, world, signals::market_scope(q, tool))?;
            let market = Market::load(state, scope, days(q, tool), keys.into_iter())
                .await?
                .with_locale(locale);
            // Never treat an unavailable feed as a matching predicate, an
            // empty ranking, or a complete export.
            let unavailable = |key: &str| shared(q, key) && market.unavailable(key);
            if unavailable(q.get("rank"))
                || rules.keys().any(|key| unavailable(key))
                || export && !market.warnings().is_empty()
            {
                return None;
            }
            Some(Arc::new(market))
        };
        let now = chrono::Utc::now().timestamp() as f64;
        Some(Self {
            query: q.clone(),
            rules: rules
                .into_iter()
                .map(|(k, v)| (k, v.resolved(now)))
                .collect(),
            snapshot,
            export,
            board: false,
            only: Vec::new(),
            world: state
                .world_helper
                .lookup_world_by_name(world)?
                .as_world()?
                .id,
            locale,
            data: i18n::data_for_locale(locale),
        })
    }
    /// The same ranking read through another layout. Its feeds must cover
    /// the columns of `q`. See `ranked::inputs`.
    pub(super) fn view(&self, q: &Query) -> Self {
        Self {
            query: q.clone(),
            ..self.clone()
        }
    }

    /// Hidden predicates and active ordering need the same inputs as
    /// visible fields. Leave feeds for unrelated fields untouched.
    pub(super) fn needs(&self, key: &str) -> bool {
        self.rules.contains_key(key)
            || self.get("rank") == key
            || self.get("metrics").split(',').any(|k| k == key)
    }

    /// Whether a column that opens by default is being printed.
    pub(super) fn prints(&self, key: &str) -> bool {
        if self.only.is_empty() {
            let shown = self.get("metrics");
            !self.export && (shown.is_empty() || shown.split(',').any(|k| k == key))
        } else {
            self.only.iter().any(|k| k == key)
        }
    }

    pub(super) fn subject<T: Reference>(&self, row: &T) -> Option<Subject> {
        self.snapshot.as_ref()?;
        row.reference(self.world)
    }
    pub(super) fn extractor<T: Reference>(&self, id: &str) -> Option<ValueExtractor<T>> {
        let key = ultros_app::market_report::field(id)?.id();
        let world = self.world;
        let snapshot = self.snapshot.clone()?;
        Some(Arc::new(move |row: &T| match row.reference(world) {
            Some(subject) => snapshot.measure(subject, key),
            None => GridValue::Missing,
        }))
    }
}

/// Add a small working set in one click. Removing the market fields only
/// removes constraints that depend on them. Preserve tool-specific choices.
pub(super) fn toggle(q: &Query, selected: &[Column]) -> String {
    let mut query = q.clone();
    let mut keys = selected
        .iter()
        .map(|c| c.key)
        .filter(|k| !shared(q, k))
        .collect::<Vec<_>>();
    if expanded(q) {
        query.0.remove("research");
        if shared(q, q.get("rank")) {
            query.0.remove("rank");
            query.0.remove("dir");
        }
        if let Ok(mut rules) = serde_json::from_str::<MetricFilters>(q.get("gf")) {
            rules.retain(|k, _| !shared(q, k));
            if rules.is_empty() {
                query.0.remove("gf");
            } else if let Ok(raw) = serde_json::to_string(&rules) {
                query.0.insert("gf".into(), raw);
            }
        }
    } else {
        query.0.insert("research".into(), "1".into());
        keys.extend([
            "market-sale-median",
            "market-listing-assessment",
            "market-trend-7",
        ]);
    }
    format!(
        "{}#tc-results",
        query.url(&[("metrics", &keys.join(",")), ("page", "")])
    )
}

pub(super) trait Reference: 'static {
    fn reference(&self, world: i32) -> Option<Subject>;

    /// Secondary sort used by the server in both directions, even for hidden columns.
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        None
    }

    /// A recipe's ID, and whether nothing says what its result sells for.
    fn board_recipe(&self) -> Option<(i32, bool)> {
        None
    }
}

fn listing(item_id: i32, hq: bool, world: Option<i32>, price: Option<i32>) -> Subject {
    Subject {
        item_id,
        hq,
        world: world.filter(|w| *w > 0),
        price: price.filter(|p| *p > 0),
        prices_loaded: true,
    }
}

impl Reference for Quote {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some(self.order())
    }

    fn reference(&self, _: i32) -> Option<Subject> {
        Some(listing(
            self.item,
            self.hq,
            self.listing_world,
            self.listing,
        ))
    }
}
impl Reference for PublicFlipRow {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some((self.item_id, self.buy_world_id, self.hq))
    }

    fn reference(&self, _: i32) -> Option<Subject> {
        Some(listing(
            self.item_id,
            self.hq,
            Some(self.buy_world_id),
            Some(self.buy_price),
        ))
    }
}
impl Reference for PublicVendorResaleRow {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some((self.item_id, 0, false))
    }

    fn reference(&self, world: i32) -> Option<Subject> {
        Some(listing(
            self.item_id,
            false,
            self.listing.map(|_| world),
            self.listing,
        ))
    }
}
impl Reference for PublicVentureRow {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some((self.task_id, self.item_id, false))
    }

    fn reference(&self, _: i32) -> Option<Subject> {
        Some(listing(
            self.item_id,
            self.hq,
            self.listing_world,
            self.listing,
        ))
    }
}
impl Reference for RecipeQuote {
    fn board_recipe(&self) -> Option<(i32, bool)> {
        Some((self.recipe_id, self.line.is_none()))
    }

    fn reference(&self, world: i32) -> Option<Subject> {
        Some(listing(
            self.item_id,
            self.hq,
            self.listing.map(|_| world),
            self.listing,
        ))
    }
}
impl Reference for PublicLeveRow {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some((self.leve_id, self.item_id, false))
    }

    fn reference(&self, _: i32) -> Option<Subject> {
        Some(listing(
            self.item_id,
            self.hq,
            self.listing.map(|l| l.world_id),
            self.listing.map(|l| l.price),
        ))
    }
}
impl Reference for PublicScripRow {
    fn reference(&self, _: i32) -> Option<Subject> {
        let ingredient = self.ingredient?;
        Some(listing(
            ingredient.item_id,
            ingredient.hq,
            ingredient.world_id,
            ingredient.listing,
        ))
    }
}
impl Reference for PublicTrendRow {
    fn board_key(&self) -> Option<(i32, i32, bool)> {
        Some((self.item_id, 0, self.hq))
    }

    fn reference(&self, world: i32) -> Option<Subject> {
        Some(listing(
            self.item_id,
            self.hq,
            Some(world),
            Some(self.current_price),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(raw: &str) -> Query {
        Query::parse(&format!("/?{raw}").parse().unwrap())
    }

    #[test]
    fn full_flips_use_one_set_of_counts_even_with_market_data_enabled() {
        let tool = "flip-finder";
        let mut q = query("scan=all&metrics=market-alive,at_list,competing,safe&rank=competing");
        q.0.insert(
            "gf".into(),
            r#"{"market-alive":{"op":"range","value":"1,"}}"#.into(),
        );
        assert!(supports(tool, &q));
        assert!(!expanded(&q));
        assert!(!shared(&q, "market-alive"));
        assert!(shared(&query(""), "market-alive"));
        assert!(shared(&q, "market-alive-units"));
        assert!(!supports(tool, &query("metrics=at_list")));
        assert!(ascending("at_list", &q));
        assert!(ascending("competing", &q));

        // A filter on the total and ranking by the original key work
        // together even when no shared market report was requested.
        let scan = Scan {
            rules: serde_json::from_str(q.get("gf")).unwrap(),
            board: true,
            ..Scan::plain(q.clone())
        };
        let grid = columns::grid(columns::DEALS, &scan, tool, flips::Deal::item).unwrap();
        assert_eq!(grid.predicates.len(), 1);
        assert!(grid.rank.is_some());

        let selected = columns::select(columns::DEALS, &q).unwrap();
        let url = toggle(&q, &selected);
        let open = query(url.trim_start_matches('?').trim_end_matches("#tc-results"));
        let menu = columns::menu(tool, &open);
        for (key, label) in [
            ("market-alive", "Total listings"),
            ("at_list", "Listings ≤ list price"),
            ("competing", "Listings ≤ score cap"),
        ] {
            let mut matches = menu.iter().filter(|c| c.key == key);
            assert_eq!(matches.next().unwrap().label, label);
            assert!(matches.next().is_none());
        }
        let selected = columns::select(columns::DEALS, &open).unwrap();
        let url = toggle(&open, &selected);
        let closed = query(url.trim_start_matches('?').trim_end_matches("#tc-results"));
        assert_eq!(closed.url(&[]), q.url(&[]));
        assert!(!expanded(&closed));
    }

    #[test]
    fn every_tool_supports_complete_metrics_but_never_ranks_page_charts() {
        for (tool, _) in TOOLS {
            let simple = query("");
            assert!(!expanded(&simple));
            assert!(
                columns::menu(tool, &simple)
                    .iter()
                    .map(|col| col.key)
                    .eq(columns::columns(tool)
                        .iter()
                        .filter(|col| !col.is_chart())
                        .map(|col| col.key))
            );
            assert_eq!(supports(tool, &query("metrics=trend")), tool == "trends");
            assert!(!supports(tool, &query("rank=trend")));
            let q = query(
                "metrics=market-listing,market-trend-7,market-floor-30&rank=market-sale-median&window=30",
            );
            assert!(supports(tool, &q), "{tool}");
            let schema = columns::menu(tool, &q);
            let labels: std::collections::HashSet<_> = schema.iter().map(|c| c.label).collect();
            assert_eq!(labels.len(), schema.len(), "{tool} has ambiguous headers");
            assert!(schema.iter().all(|c| !c.is_chart()));
            for rank in [
                "market-drift-7",
                "market-floor-30",
                "market-trend-7",
                "market-unknown",
            ] {
                assert!(!supports(tool, &query(&format!("rank={rank}"))));
            }
        }
        assert_eq!(days(&query(""), "trends"), 30);
        assert_eq!(days(&query(""), "vendor-sell"), 7);
        assert!(!supports("trends", &query("window=1")));
    }

    #[test]
    fn closing_market_columns_keeps_tool_constraints_order_and_hidden_native_rules() {
        let mut q =
            query("metrics=tax,market-trend-7,profit&rank=market-sales&dir=asc&profit=70&page=2");
        q.0.insert("gf".into(), r#"{"market-sale-median":{"op":"present","value":""},"tax":{"op":"range","value":"2,"}}"#.into());
        let selected = columns::select(columns::VENDOR, &q).unwrap();
        let url = toggle(&q, &selected);
        let closed = query(url.trim_start_matches('?').trim_end_matches("#tc-results"));
        assert_eq!(closed.get("metrics"), "tax,profit");
        assert_eq!(closed.get("profit"), "70");
        for key in ["rank", "dir", "page", "research"] {
            assert_eq!(closed.get(key), "");
        }
        assert_eq!(closed.get("gf"), r#"{"tax":{"op":"range","value":"2,"}}"#);
        assert!(!expanded(&closed));
        assert!(supports("vendor-sell", &closed));
    }
}
