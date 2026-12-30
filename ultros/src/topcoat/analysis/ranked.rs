//! A finished ranking, kept as its typed rows. Columns only decide what is
//! printed, so the page, its board and a column a reader adds a minute later
//! all read one scan. They cannot disagree about the order or a price, and
//! only a column with inputs of its own needs another scan.
use super::*;
use std::{mem::size_of, ops::Range, sync::Arc};
use ultros_grid_core::metrics::MetricFilters;

/// Names, places and nested lists behind a row, on top of its own fields.
const HEAP: usize = 256;

static RANKINGS: LazyLock<Shelf<Ranked>> = LazyLock::new(|| {
    Shelf::new(
        Duration::from_secs(45),
        Duration::from_secs(300),
        80 * 1024 * 1024,
    )
});

/// Text printed from a ranking lasts as long as that ranking can. Its key
/// holds the ranking's id, so a fresh scan never meets old text.
pub(super) fn prints<V: Send + Sync + 'static>(budget: usize) -> Shelf<V> {
    let kept = Duration::from_secs(300);
    Shelf::new(kept, kept, budget)
}

trait Rows: Send + Sync {
    fn print(&self, q: &market::Scan, total: usize, range: Range<usize>) -> Option<Table>;
    fn find(&self, item: i32) -> Option<usize>;
}

struct Typed<T: 'static, M> {
    rows: Vec<T>,
    tool: String,
    fields: &'static [Field<T>],
    map: M,
    item: Option<fn(&T) -> i32>,
}

impl<T, M> Rows for Typed<T, M>
where
    T: market::Reference + Send + Sync,
    M: Fn(&T, Vec<String>, &market::Scan) -> Row + Send + Sync,
{
    fn print(&self, q: &market::Scan, total: usize, range: Range<usize>) -> Option<Table> {
        let end = range.end.min(self.rows.len());
        let rows = &self.rows[range.start.min(end)..end];
        render_rows(rows, total, q, &self.tool, self.fields, &self.map)
    }

    fn find(&self, item: i32) -> Option<usize> {
        let read = self.item?;
        self.rows.iter().position(|row| read(row) == item)
    }
}

pub(super) struct Ranked {
    /// Lets a browser say which ranking it already holds.
    pub id: String,
    pub notice: Option<String>,
    pub hidden_estimates: usize,
    /// Rows that match everything but were left out for a flagged price.
    pub hidden_flagged: usize,
    /// A change in filter or ranking can change which recipe costs get priced.
    pub capped_costs: bool,
    total: usize,
    /// Approximate bytes.
    size: usize,
    scan: market::Scan,
    rows: Box<dyn Rows>,
}

impl Ranked {
    /// `map` runs whenever these rows are printed. It reads the columns from
    /// the view it is handed, which need not be the one that was ranked.
    pub fn new<T: market::Reference + Send + Sync>(
        rows: Vec<T>,
        total: usize,
        q: &market::Scan,
        tool: &str,
        fields: &'static [Field<T>],
        map: impl Fn(&T, Vec<String>, &market::Scan) -> Row + Send + Sync + 'static,
    ) -> Self {
        Self::build(rows, total, q, tool, fields, map, None)
    }

    /// A ranking that a search result can open at its own row.
    pub fn searchable<T: market::Reference + Send + Sync>(
        data: AgentEnvelope<Vec<T>>,
        q: &market::Scan,
        tool: &str,
        fields: &'static [Field<T>],
        item: fn(&T) -> i32,
        map: impl Fn(&T, Vec<String>, &market::Scan) -> Row + Send + Sync + 'static,
    ) -> Self {
        let total = data.total_matches.unwrap_or(data.data.len());
        Self::build(data.data, total, q, tool, fields, map, Some(item))
    }

    pub fn from_service<T: market::Reference + Send + Sync>(
        data: AgentEnvelope<Vec<T>>,
        q: &market::Scan,
        tool: &str,
        fields: &'static [Field<T>],
        map: impl Fn(&T, Vec<String>, &market::Scan) -> Row + Send + Sync + 'static,
    ) -> Self {
        let total = data.total_matches.unwrap_or(data.data.len());
        Self::new(data.data, total, q, tool, fields, map)
    }

    fn build<T: market::Reference + Send + Sync>(
        rows: Vec<T>,
        total: usize,
        q: &market::Scan,
        tool: &str,
        fields: &'static [Field<T>],
        map: impl Fn(&T, Vec<String>, &market::Scan) -> Row + Send + Sync + 'static,
        item: Option<fn(&T) -> i32>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            notice: None,
            hidden_estimates: 0,
            hidden_flagged: 0,
            capped_costs: false,
            total,
            size: rows.len() * (size_of::<T>() + HEAP),
            scan: q.clone(),
            rows: Box::new(Typed {
                rows,
                tool: tool.to_owned(),
                fields,
                map,
                item,
            }),
        }
    }

    /// Recent sales only describe a row unless the view filters or ranks by
    /// them, so losing them costs a notice and some blank cells.
    pub fn sampled(mut self, available: bool) -> Self {
        if !available {
            let locale = self.scan.locale;
            self.notice = Some(td_string!(locale, analyzer_recent_sample_unavailable).to_owned());
        }
        self
    }

    fn print(&self, scan: &market::Scan, range: Range<usize>) -> Option<Table> {
        let mut table = self.rows.print(scan, self.total, range)?;
        table.notice.clone_from(&self.notice);
        table.hidden_estimates = self.hidden_estimates;
        table.hidden_flagged = self.hidden_flagged;
        table.capped_costs = self.capped_costs;
        Some(table)
    }

    /// One page in the columns of `q`, which must be a view of this ranking.
    /// A search `target` opens the page that has it, if any does.
    pub fn page(&self, q: &Query, number: usize, target: Option<i32>) -> Option<Table> {
        let revealed = target.and_then(|item| self.rows.find(item));
        let page = match target {
            Some(_) => revealed.unwrap_or(0) / SIZE,
            None => number.saturating_sub(1),
        };
        let start = page.saturating_mul(SIZE);
        let range = start..start.saturating_add(SIZE);
        let mut table = self.print(&self.scan.view(q), range)?;
        table.revealed = revealed;
        Some(table)
    }

    /// Every row, with the amounts behind the text. Prints only the columns
    /// named in `only`, unless that is empty.
    pub fn board(&self, q: &Query, only: &[String]) -> Option<Table> {
        let mut scan = self.scan.view(q);
        scan.board = true;
        scan.only = only.to_vec();
        self.print(&scan, 0..usize::MAX)
    }

    /// Every row in the columns it was ranked with.
    pub fn all(&self) -> Option<Table> {
        self.print(&self.scan, 0..usize::MAX)
    }
}

/// What changes the text of a ranking and nothing else about it.
const LAYOUT: [(&str, &str); 7] = [
    ("metrics", ""),
    ("col-widths", ""),
    ("page", ""),
    ("item", ""),
    ("full", ""),
    ("world", ""),
    ("lang", ""),
];

/// Shown columns that need prices, sales or listings of their own. Two
/// layouts that agree on these print from the same ranking. Anything a
/// calculation loads for a visible column alone has to be named here.
fn inputs(tool: &str, q: &Query) -> Vec<String> {
    let shown = q.get("metrics").split(',').collect::<Vec<_>>();
    let rules: MetricFilters = serde_json::from_str(q.get("gf")).unwrap_or_default();
    let needs = |keys: &[&str]| {
        keys.iter()
            .any(|key| shown.contains(key) || q.get("rank") == *key || rules.contains_key(*key))
    };
    let mut inputs = Vec::<String>::new();
    match tool {
        "flip-finder" if flips::full(q) && needs(&flips::CHECKED) => inputs.push("checks".into()),
        "fc-crafting-analyzer" if needs(&["daily_sales"]) => inputs.push("rates".into()),
        "leve-analyzer" => {
            if needs(&["average", "daily_sales"]) {
                inputs.push("sample".into());
            }
            if needs(&["craft"]) {
                inputs.push("craft".into());
            }
        }
        "recipe-analyzer" => {
            let priced = shown.iter().filter(|key| recipes::priced(key));
            inputs.extend(priced.map(|key| (*key).to_owned()));
            // With subcrafts only two comparisons can run, first come first
            // served. Otherwise their order changes nothing.
            if q.get("subcrafts") != "1" {
                inputs.sort_unstable();
            }
        }
        _ => {}
    }
    if shown.iter().any(|key| market::shared(q, key)) {
        let keys = shown.into_iter().filter(|key| market::shared(q, key));
        inputs.push("market".into());
        inputs.extend(report::feeds(keys, market::days(q, tool)));
    }
    inputs
}

fn key(tool: &str, world: &str, q: &Query, levels: &CrafterLevels, locale: Locale) -> String {
    format!(
        "{tool}|{world}|{}|{}|{levels:?}|{}",
        locale.as_str(),
        q.url(&LAYOUT),
        inputs(tool, q).join(",")
    )
}

/// The ranking behind a view, shared by everyone who asks for the same market
/// and filters. On-hand quantities never enter it.
pub(super) async fn shared(
    state: &WebState,
    q: &Query,
    tool: &str,
    world: &str,
    levels: CrafterLevels,
    locale: Locale,
) -> Option<Arc<Ranked>> {
    let key = key(tool, world, q, &levels, locale);
    let (state, q) = (state.clone(), q.clone());
    let (tool, world) = (tool.to_owned(), world.to_owned());
    RANKINGS
        .get(key, move || async move {
            let pricing = Pricing {
                levels,
                stock: None,
            };
            let window = ResultWindow::Board;
            let ranked = rank(&state, &q, &tool, &world, window, pricing, locale).await?;
            let size = ranked.size;
            Some((ranked, size))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(pairs: &[(&str, &str)]) -> Query {
        Query(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    fn same(tool: &str, a: &[(&str, &str)], b: &[(&str, &str)]) -> bool {
        let key = |pairs| {
            let levels = CrafterLevels::default();
            key(tool, "Siren", &query(pairs), &levels, Locale::en)
        };
        key(a) == key(b)
    }

    /// A hundred ventures, with item 57 at two places in the ranking.
    fn ventures() -> Ranked {
        let rows = (0..100)
            .map(|i| PublicVentureRow {
                task_id: i,
                item_id: if i == 90 { 57 } else { i },
                item_name: String::new(),
                job_category: "MIN".into(),
                price_basis: "sale_median",
                level: 50,
                quantity: 10 + i,
                unit_price: 1000 - i,
                hq: false,
                listing: None,
                listing_world: None,
                average: None,
                total_value: 0,
                daily_sales: 1.,
                recent_sales_count: Some(1),
                item_url: String::new(),
            })
            .collect();
        Ranked::searchable(
            AgentEnvelope::new(String::new(), None, rows),
            &market::Scan::plain(query(&[("metrics", "price")])),
            "venture-analyzer",
            columns::VENTURES,
            |r| r.item_id,
            |r, values, q| Row {
                item: r.item_id,
                hq: None,
                list_quantity: None,
                meta: q.get("metrics").to_owned(),
                warning: String::new(),
                values,
                detail: String::new(),
                listing_world: None,
                action: None,
                batch: None,
                trace: None,
            },
        )
    }

    #[test]
    fn one_ranking_prints_any_page_in_any_columns() {
        let ranked = ventures();
        let view = query(&[("metrics", "qty,price")]);
        let first = ranked.page(&view, 1, None).unwrap();
        assert_eq!((first.rows.len(), first.total), (SIZE, 100));
        assert_eq!(first.rows[1].values, ["11", "999"]);
        // The row reads the columns in view, not the ones it was ranked with.
        assert_eq!(first.rows[1].meta, "qty,price");
        assert!(first.order.is_empty());
        let last = ranked.page(&view, 3, None).unwrap();
        assert_eq!((last.rows.len(), last.rows[0].item), (20, 80));
        let beyond = ranked.page(&view, 10_000, None).unwrap();
        assert_eq!((beyond.rows.len(), beyond.total), (0, 100));
    }

    #[test]
    fn a_search_opens_the_page_with_its_first_match() {
        let ranked = ventures();
        let view = query(&[]);
        let found = ranked.page(&view, 1, Some(57)).unwrap();
        assert_eq!(found.revealed, Some(57));
        assert_eq!((found.rows.len(), found.rows[0].item), (SIZE, 40));
        let absent = ranked.page(&view, 1, Some(5000)).unwrap();
        assert_eq!((absent.revealed, absent.rows[0].item), (None, 0));
    }

    #[test]
    fn a_board_can_print_one_column_of_a_wider_view() {
        let ranked = ventures();
        let view = query(&[("metrics", "qty,price,level")]);
        let whole = ranked.board(&view, &[]).unwrap();
        let part = ranked.board(&view, &["price".to_owned()]).unwrap();
        let keys = |t: &Table| t.columns.iter().map(|c| c.key).collect::<Vec<_>>();
        assert_eq!(keys(&whole), ["qty", "price", "level"]);
        assert_eq!(keys(&part), ["price"]);
        assert_eq!((whole.rows.len(), part.rows.len()), (100, 100));
        for (a, b) in whole.rows.iter().zip(&part.rows) {
            assert_eq!(a.values[1..2], b.values);
            assert_eq!(a.meta, b.meta);
        }
        assert_eq!(part.order[3].amounts, [Some(997.)]);
    }

    #[test]
    fn layouts_share_a_ranking_and_filters_do_not() {
        let all = ("scan", "all");
        let shown = |keys| [all, ("metrics", keys)];
        assert!(same("flip-finder", &shown("cost,profit"), &shown("roi")));
        assert!(same("flip-finder", &shown("cost"), &[all]));
        assert!(same(
            "flip-finder",
            &shown("cost"),
            &[
                all,
                ("metrics", "cost"),
                ("page", "3"),
                ("col-widths", "cost.90"),
                ("lang", "en")
            ],
        ));
        assert!(!same("flip-finder", &shown("cost"), &[("metrics", "cost")]));
        assert!(!same(
            "flip-finder",
            &shown("cost"),
            &[all, ("metrics", "cost"), ("roi", "30")]
        ));
        assert!(!same(
            "flip-finder",
            &shown("cost"),
            &[all, ("metrics", "cost"), ("rank", "roi")]
        ));
    }

    #[test]
    fn a_column_with_its_own_inputs_gets_its_own_ranking() {
        let all = ("scan", "all");
        // Listings are checked once for every column that reads them.
        let shown = |keys| [all, ("metrics", keys)];
        for key in flips::CHECKED {
            assert!(!same("flip-finder", &shown("cost"), &shown(key)), "{key}");
            assert!(same("flip-finder", &shown("best"), &shown(key)), "{key}");
        }
        // Quick picks still read the total from the market feeds.
        let picks = |keys| [("metrics", keys)];
        assert!(!same(
            "flip-finder",
            &picks("cost"),
            &picks("cost,market-alive")
        ));
        assert!(!same("flip-finder", &shown("cost"), &shown("cost,best")));
        assert!(same("flip-finder", &shown("best"), &shown("cost,checked")));
        let ranked = |keys| [all, ("rank", "best"), ("metrics", keys)];
        assert!(same("flip-finder", &ranked("cost"), &ranked("cost,best")));

        let shown = |keys| [("metrics", keys)];
        assert!(!same(
            "leve-analyzer",
            &shown("cost"),
            &shown("cost,average")
        ));
        assert!(same(
            "leve-analyzer",
            &shown("daily_sales"),
            &shown("average")
        ));
        assert!(!same("leve-analyzer", &shown("average"), &shown("craft")));
        assert!(!same(
            "fc-crafting-analyzer",
            &shown("cost"),
            &shown("daily_sales")
        ));
        assert!(!same(
            "recipe-analyzer",
            &shown("cost"),
            &shown("cost,travel")
        ));
        assert!(same(
            "recipe-analyzer",
            &shown("travel,cost,min_cost"),
            &shown("min_cost,travel")
        ));
        let capped = |keys| [("subcrafts", "1"), ("metrics", keys)];
        assert!(!same(
            "recipe-analyzer",
            &capped("avg_cost,min_cost"),
            &capped("min_cost,avg_cost")
        ));
        // Two market columns from one feed, one that needs none, then no
        // market data at all.
        let shared = "cost,market-last-sold,market-confidence";
        assert!(same(
            "vendor-resale",
            &shown("market-last-sold"),
            &shown(shared)
        ));
        assert!(!same(
            "vendor-resale",
            &shown("market-listing"),
            &shown(shared)
        ));
        assert!(!same(
            "vendor-resale",
            &shown("market-listing"),
            &shown("cost")
        ));
    }
}
