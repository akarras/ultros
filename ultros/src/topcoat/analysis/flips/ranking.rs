//! Rank a single resale slot. Never change the player's chosen revenue
//! basis, tax switch, or profit filters to calculate the recommendation.
use super::*;
use ultros_calc::analysis::{flip_estimated_sale_price, flip_profit};
use ultros_db::listings::{FlipOffer, FlipQuote};

const COLUMNS: &str = "best,cost,stack_cost,price,profit,roi,daily_sales,confidence,source,dc";
pub(super) const DEFAULT: &[(&str, &str)] = &[
    ("scan", "all"),
    ("rank", "best"),
    ("roi", "30"),
    ("min-buy", "5000"),
    ("last-sold", "1d"),
    ("metrics", COLUMNS),
];

pub(in crate::topcoat::analysis) fn presets(locale: Locale) -> [legacy::StartingView; 4] {
    let preset = |title: [&str; 7], description: [&str; 7], changes: &[(&str, &str)]| {
        let mut q = Query::default();
        for &(key, value) in DEFAULT.iter().chain(changes) {
            q.0.insert(key.into(), value.into());
        }
        legacy::StartingView {
            label: title[i18n::locale_index(locale)].into(),
            description: description[i18n::locale_index(locale)].into(),
            query: q.url(&[]),
        }
    };
    [
        preset(
            [
                "Best flips",
                "おすすめの転売",
                "Beste Geschäfte",
                "Meilleures reventes",
                "추천 거래",
                "最佳转卖",
                "最佳轉賣",
            ],
            [
                "Reliable profit per retainer slot",
                "出品枠あたりの安定した利益",
                "Verlässlicher Gewinn pro Verkaufsplatz",
                "Bénéfice fiable par emplacement",
                "판매 칸당 안정적인 수익",
                "每个出售栏位的稳定利润",
                "每個出售欄位的穩定利潤",
            ],
            &[],
        ),
        preset(
            [
                "Fast movers",
                "売れ筋",
                "Schnelldreher",
                "Ventes rapides",
                "빠른 판매",
                "畅销品",
                "暢銷品",
            ],
            [
                "Most sales per day",
                "1日の販売数順",
                "Meiste Verkäufe pro Tag",
                "Ventes par jour",
                "일일 판매량순",
                "按日销量排序",
                "按日銷量排序",
            ],
            &[("rank", "daily_sales")],
        ),
        preset(
            [
                "Big wins",
                "高利益",
                "Große Gewinne",
                "Gros bénéfices",
                "높은 수익",
                "高利润",
                "高利潤",
            ],
            [
                "Highest profit per unit",
                "単価利益順",
                "Höchster Stückgewinn",
                "Bénéfice par unité",
                "개당 수익순",
                "按单件利润排序",
                "按單件利潤排序",
            ],
            &[("rank", "profit")],
        ),
        preset(
            [
                "Small budget",
                "少額投資",
                "Kleines Budget",
                "Petit budget",
                "소액 투자",
                "低预算",
                "低預算",
            ],
            [
                "Highest return · stacks up to 100,000 gil",
                "利益率順 · 1組10万ギルまで",
                "Höchste Rendite · Stapel bis 100.000 Gil",
                "Rendement · piles de 100 000 gils max.",
                "수익률순 · 묶음당 10만 길 이하",
                "按回报率 · 每组不超过10万金币",
                "按報酬率 · 每組不超過10萬金幣",
            ],
            &[
                ("rank", "roi"),
                ("min-buy", "1"),
                ("gf", r#"{"stack_cost":{"op":"range","value":",100000"}}"#),
            ],
        ),
    ]
}

#[derive(Default)]
pub(in crate::topcoat::analysis) struct Recommendation {
    pub safe: i32,
    pub typical_quantity: Option<f64>,
    pub best: Option<i32>,
    pub stack_cost: Option<i64>,
    pub quantity: Option<u32>,
    pub listings: Option<ListingCounts>,
    pub age: Option<i64>,
}

/// Always compare the two prices against the same selling-world board.
/// An unavailable quote is distinct from an empty board.
#[derive(Clone, Copy)]
pub(in crate::topcoat::analysis) struct ListingCounts {
    pub total: i64,
    pub at_list: i64,
    pub at_cap: i64,
}

pub(super) fn capped_price(estimate: i32, vwap: Option<u32>) -> i32 {
    vwap.and_then(|p| i32::try_from(p).ok())
        .filter(|p| *p > 0)
        .map_or(estimate, |p| estimate.min(p))
}

impl Recommendation {
    fn apply(
        &mut self,
        quote: Option<&FlipQuote>,
        cost: i32,
        rate: f32,
        confidence: u8,
        estimated: bool,
        drift: Option<f32>,
    ) {
        if let Some(q) = quote {
            self.age = q.age_seconds.map(|age| age.max(0));
            self.listings = Some(ListingCounts {
                total: q.home_listings,
                at_list: q.at_list,
                at_cap: q.competing,
            });
            if q.price != Some(cost) {
                // A cached cross-world floor that has moved is no longer a
                // verified opportunity. Leave the snapshot visible for review.
                return;
            }
            let Some(units) = q.quantity.filter(|&n| n > 0) else {
                return;
            };
            self.quantity = Some(units as u32);
            self.stack_cost = Some(i64::from(units) * i64::from(cost));
        }
        // A newer sell listing can erase the margin even when the buy
        // stack still matches. Keep the original snapshot for its filters.
        let sale = flip_estimated_sale_price(self.safe, quote.and_then(|q| q.home_floor));
        let net = f64::from(flip_profit(sale, cost, true).max(0));
        let demand = f64::from(rate).max(0.);
        let support = match confidence {
            3 => 1.,
            2 => 0.75,
            1 => 0.4,
            _ => 0.,
        };
        let evidence = if estimated { 0.6 } else { 1. };
        // Count listings ahead in days of demand. Halve the score for
        // each of one day's queue, six hours of age, or a 25% drop.
        let queue = self
            .listings
            .map_or(0.5, |n| 1. / (1. + n.at_cap as f64 / demand.max(0.01)));
        let freshness = self.age.map_or(0.5, |age| 1. / (1. + age as f64 / 21600.));
        let stability = drift.map_or(0.8, |pct| 1. / (1. + f64::from(-pct).max(0.) / 25.));
        // A player must buy the whole stack. Discount capital tied up
        // beyond a typical sale, with no penalty for ordinary bulk goods.
        let capital = self
            .typical_quantity
            .zip(self.stack_cost)
            .map_or(1., |(units, stack)| {
                (units * f64::from(cost) / stack as f64).min(1.)
            });
        self.best = Some(
            (net * demand.min(1.) * support * evidence * queue * freshness * stability * capital)
                .round() as i32,
        );
    }
}

pub(super) async fn enrich(state: &WebState, home: i32, rows: &mut [Deal]) -> bool {
    let offers = rows
        .iter()
        .map(|r| FlipOffer {
            item_id: r.item(),
            hq: r.hq(),
            world_id: r.data.inner.cheapest_world_id,
            list_price: r.data.inner.estimated_sale_price,
            capped_price: r.recommendation.safe,
        })
        .collect::<Vec<_>>();
    let quotes = state
        .db
        .flip_quotes(home, &offers)
        .await
        .map_err(|err| tracing::warn!(%err, "Flip Finder listing checks unavailable"))
        .ok();
    let available = quotes.is_some();
    let quotes = quotes
        .unwrap_or_default()
        .into_iter()
        .map(|q| ((q.item_id, q.world_id, q.hq), q))
        .collect::<HashMap<_, _>>();
    for row in rows {
        let quote = quotes.get(&row.order());
        row.recommendation.apply(
            quote,
            row.data.inner.cheapest_price,
            row.daily_sales.unwrap_or_default(),
            if row.flagged { 0 } else { row.rank },
            row.estimated || row.vwap.is_none(),
            row.drift,
        );
    }
    available
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_board_can_have_no_listings_at_the_score_cap() {
        let quote = FlipQuote {
            item_id: 50337,
            hq: false,
            world_id: 2,
            price: Some(300_000),
            quantity: Some(1),
            age_seconds: Some(0),
            home_floor: Some(497_978),
            home_listings: 6,
            at_list: 2,
            competing: 0,
        };
        let mut r = Recommendation {
            safe: capped_price(497_978, Some(495_737)),
            ..Default::default()
        };
        r.apply(Some(&quote), 300_000, 1., 3, false, Some(0.));
        assert_eq!(r.best, Some(flip_profit(495_737, 300_000, true)));
        let counts = r.listings.unwrap();
        assert_eq!((counts.total, counts.at_list, counts.at_cap), (6, 2, 0));
        let detail = counts.detail_in(Locale::en, "Gilgamesh", false, 497_978, r.safe);
        assert!(detail.contains("6 NQ listings on Gilgamesh"));
        assert!(detail.contains("2 at or below the 497,978 gil list price"));
        assert!(detail.contains("0 at or below the 495,737 gil score cap"));

        let mut unavailable = Recommendation::default();
        unavailable.apply(None, 300_000, 1., 3, false, Some(0.));
        assert!(unavailable.listings.is_none());
    }

    #[test]
    fn score_limits_velocity_and_discounts_weaker_signals() {
        assert_eq!(capped_price(20000, Some(15000)), 15000);
        assert_eq!(capped_price(20000, None), 20000);
        assert_eq!(capped_price(20000, Some(0)), 20000);
        assert_eq!(capped_price(20000, Some(30000)), 20000);
        let score = |rate, rank, estimated, drift, competing, age_seconds, price| {
            let quote = FlipQuote {
                item_id: 1,
                world_id: 2,
                hq: false,
                price,
                quantity: Some(25),
                age_seconds,
                home_floor: None,
                home_listings: competing,
                at_list: competing,
                competing,
            };
            let mut r = Recommendation {
                safe: 20000,
                ..Default::default()
            };
            r.apply(Some(&quote), 5000, rate, rank, estimated, drift);
            r
        };
        let fresh = score(1., 3, false, Some(0.), 0, Some(0), Some(5000));
        assert_eq!(fresh.best, Some(14000));
        assert_eq!(fresh.stack_cost, Some(125000));
        assert_eq!(fresh.quantity, Some(25));
        assert_eq!(
            score(80., 3, false, Some(5.), 0, Some(0), Some(5000)).best,
            fresh.best
        );
        for r in [
            score(0.5, 3, false, Some(0.), 0, Some(0), Some(5000)),
            score(1., 3, false, Some(-25.), 0, Some(0), Some(5000)),
            score(1., 3, false, Some(0.), 1, Some(0), Some(5000)),
            score(1., 3, false, Some(0.), 0, Some(21600), Some(5000)),
        ] {
            assert_eq!(r.best, Some(7000));
        }
        let mut large = Recommendation {
            safe: 20000,
            typical_quantity: Some(5.),
            ..Default::default()
        };
        let quote = FlipQuote {
            item_id: 1,
            world_id: 2,
            hq: false,
            price: Some(5000),
            quantity: Some(20),
            age_seconds: Some(0),
            home_floor: None,
            home_listings: 0,
            at_list: 0,
            competing: 0,
        };
        large.apply(Some(&quote), 5000, 1., 3, false, Some(0.));
        assert_eq!(large.best, Some(3500));
        let thin = score(1., 1, true, None, 0, None, Some(5000));
        assert!(thin.best > Some(0) && thin.best < fresh.best);
        assert_eq!(score(1., 3, false, None, 0, None, None).best, None);
        let changed = score(1., 3, false, None, 0, None, Some(6000));
        assert_eq!(changed.stack_cost, None);
        assert_eq!(changed.quantity, None);
        assert_eq!(changed.best, None);
    }

    #[test]
    fn score_respects_a_lower_verified_home_floor_without_raising_the_snapshot_price() {
        for (home_floor, expected) in [(5000, 0), (10000, 2250), (25000, 14000)] {
            let quote = FlipQuote {
                item_id: 1,
                world_id: 2,
                hq: false,
                price: Some(5000),
                quantity: Some(2),
                age_seconds: Some(0),
                home_floor: Some(home_floor),
                home_listings: 1,
                at_list: i64::from(home_floor <= 20000),
                competing: i64::from(home_floor <= 20000),
            };
            let mut r = Recommendation {
                safe: 20000,
                ..Default::default()
            };
            r.apply(Some(&quote), 5000, 1., 3, false, Some(0.));
            assert_eq!(r.best, Some(expected));
            assert_eq!(r.safe, 20000);
            assert_eq!(r.stack_cost, Some(10000));
        }
    }

    #[test]
    fn native_presets_are_valid_and_default_is_reproducible() {
        for (i, preset) in presets(Locale::en).iter().enumerate() {
            let mut q = Query::parse(&format!("/flip-finder{}", preset.query).parse().unwrap());
            legacy::translate("flip-finder", &mut q, Some("Gilgamesh")).unwrap();
            assert!(crate::topcoat::analysis::supports("flip-finder", &q));
            let specs = columns::specs(&columns::menu_in(Locale::en, "flip-finder", &q));
            assert!(
                fields::Filters::read_in(Locale::en, &q, &specs, &[])
                    .unwrap()
                    .problem
                    .is_none()
            );
            if i == 0 {
                let mut bare = Query::default();
                open_view("flip-finder", &mut bare);
                assert_eq!(bare.url(&[]), q.url(&[]));
            }
        }
    }
}
