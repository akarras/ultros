use super::*;
use ultros_api_types::{
    price_series::{PriceBucket, PriceSeriesEntry},
    world::{Datacenter, Region, World, WorldData},
};

const NOW: i64 = 1_780_000_024;

fn study(params: &str, scope: &str, latest: Option<i64>) -> Study {
    let dc = Datacenter {
        id: 4,
        name: "Aether".into(),
        region_id: 3,
        worlds: vec![
            World {
                id: 1,
                datacenter_id: 4,
                name: "Gilgamesh".into(),
            },
            World {
                id: 2,
                datacenter_id: 4,
                name: "Cactuar".into(),
            },
        ],
    };
    let region = Region {
        id: 3,
        name: "North-America".into(),
        datacenters: vec![dc],
    };
    let zones = WorldHelper::new(WorldData {
        regions: vec![region],
    });
    Study::new(
        &Query::parse(&format!("/item/5057?{params}").parse().unwrap()),
        scope,
        5057,
        Arc::new(zones),
        latest,
        NOW,
    )
    .unwrap()
}

#[test]
fn ordinary_item_and_compact_comparison_skip_the_study() {
    let active = |path: &str| open(&Query::parse(&path.parse().unwrap()));
    assert!(!active("/item/5057"));
    assert!(!active("/item/5057?period=30&against=Midgardsormr"));
    assert!(!active("/item/5057?mode=price&view=sources"));
    assert!(active("/item/5057?view=grid"));
    assert!(active("/item/5057?group=world&range=7d"));
    assert!(active("/item/5057?hq=true"));
}

#[test]
fn classic_parameters_keep_their_meaning() {
    let s = study(
        "group=region&hq=true&mode=candles&range=7d&to=40&from=50&overlays=none",
        "Gilgamesh",
        None,
    );
    assert_eq!(s.mode, ChartMode::Candles);
    assert_eq!(s.group, GroupLevel::World);
    assert!(!s.overlays.market_average);
    assert!(s.has_pressure());
    assert_eq!(s.window, Some((NOW.div_euclid(60) * 60 - 604800, NOW)));
    let api = s.price_path();
    assert!(api.contains("hq=hq") && !api.contains("to="));
    assert!(!api.contains("buckets_only"));
    assert_eq!(
        study("mode=price", "Aether", None).preset,
        Some(RangePreset::All)
    );
    assert_eq!(
        study("mode=price", "Aether", Some(NOW - 200)).preset,
        Some(RangePreset::Week)
    );
    let s = study(
        "mode=price&view=grid&cellscale=true&group=world&sort=change",
        "Aether",
        None,
    );
    assert!(s.grid && s.cellscale && !s.has_floor() && !s.has_pressure());
    assert_eq!(s.sort, GridSort::Change);
    assert!(s.link(&[("mode", "range")]).contains("range=all"));
}

#[test]
fn browser_dates_are_utc_and_normalized_to_shared_epoch_links() {
    let s = study(
        "from=2024-01-01T00%3A00%3A10&to=1704067200&quality=nq&overlays=pct",
        "Gilgamesh",
        None,
    );
    assert_eq!(s.window, Some((1_704_067_200, 1_704_067_210)));
    assert_eq!(
        s.price_path(),
        "/api/v1/price_series/Gilgamesh/5057?hq=nq&from=1704067200&to=1704067210&group=world"
    );
    assert!(s.indexed() && !s.has_floor());
    assert!(s.classic().contains("from=1704067200"));
    assert_eq!(instant("-1"), None);
    assert_eq!(instant("4294967296"), None);
    assert_eq!(instant("2026-02-30T08:33"), None);
}

fn prices() -> PriceSeries {
    let ts = DateTime::from_timestamp(NOW - 1000, 0).unwrap().naive_utc();
    let entry = |id, price| PriceSeriesEntry {
        id,
        buckets: vec![PriceBucket {
            ts,
            open: price,
            high: price + 9,
            low: price - 1,
            close: price + 2,
            sales: 3,
            units: 7,
            gil: i64::from(price) * 7,
            p25: price - 1,
            p50: price,
            p75: price + 1,
        }],
    };
    // Reversed by name so legend order and observations cannot be zipped
    // accidentally in API order.
    PriceSeries {
        bucket_seconds: 3600,
        group: SeriesGroup::World,
        from: ts,
        to: ts,
        series: vec![entry(1, 120), entry(2, 85)],
        raw: None,
    }
}

#[test]
fn latest_comparison_skips_unmatched_and_empty_intervals_and_preserves_fractions() {
    let series = prices();
    let first = series.series[0].buckets[0];
    let mut newer = first;
    newer.ts += chrono::Duration::hours(1);
    let mut latest = newer;
    latest.ts += chrono::Duration::hours(1);
    let mut other = first;
    other.gil += 1;
    other.close -= 10;
    other.p50 += 8;
    let mut empty = newer;
    empty.units = 0;
    let left = [first, newer, latest];
    let right = [other, empty];
    let label = |mode| {
        let gap = comparison::Gap::latest(mode, &left, &right).unwrap();
        assert_eq!(gap.at, NOW - 1000);
        gap.label("Gilgamesh", "Cactuar")
    };
    assert_eq!(label(ChartMode::Price), "Gilgamesh lower by 0.14 gil");
    assert_eq!(label(ChartMode::Range), "Gilgamesh lower by 8 gil");
    assert_eq!(label(ChartMode::Candles), "Cactuar lower by 10 gil");
    assert!(comparison::Gap::latest(ChartMode::Price, &left[1..], &right).is_none());
    assert_eq!(gil_hundredths(123401), "1,234.01");
    assert_eq!(gil_hundredths(123440), "1,234.4");
    assert_eq!(gil_hundredths(123400), "1,234");
}

#[test]
fn peers_use_one_price_query_and_keep_primary_only_overlays_separate() {
    for view in ["overlay", "grid"] {
        let s = study(
            &format!("view={view}&against=Cactuar&range=7d"),
            "Gilgamesh",
            None,
        );
        assert!(s.price_path().ends_with("&group=world&against=Cactuar"));
        assert!(!s.endpoint("floor_history").contains("against"));
        assert!(!s.endpoint("undercut_pressure").contains("against"));
        let panel = s.sales(&prices(), None, None).unwrap();
        assert_eq!(panel.gap.unwrap().at, NOW - 1000);
        assert!(s.compact().contains("against=Cactuar"));
        let hidden = study(
            &format!("view={view}&against=Cactuar&show=none,%2BGilgamesh"),
            "Gilgamesh",
            None,
        );
        assert!(hidden.sales(&prices(), None, None).unwrap().gap.is_none());
    }
    let candles = study(
        "against=Cactuar&mode=candles&view=overlay&goal=86",
        "Gilgamesh",
        None,
    );
    assert!(candles.grid);
    assert_eq!(candles.query.get("view"), "overlay");
    let both = candles.sales(&prices(), None, None).unwrap();
    assert_eq!(both.guide.count, 2);
    assert_eq!(both.lanes.len(), 2);
    assert!(both.gap.is_some());
    for params in [
        "against=Cactuar&mode=density",
        "against=Gilgamesh",
        "against=Aether",
    ] {
        let s = study(params, "Gilgamesh", None);
        assert!(s.peer().is_none());
        assert!(!s.price_path().contains("against"));
    }
}

#[tokio::test]
async fn alert_link_keeps_the_language_without_copying_chart_settings() {
    let study = study("goal=85&lang=ja&range=7d", "Aether", None);
    let html = study.goal_html(None).await.unwrap();
    let alert = html
        .split_once("/alerts?")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert!(alert.contains("price=85"));
    assert!(alert.contains("&amp;lang=ja"));
    assert!(!alert.contains("range="));
}

#[test]
fn goals_use_the_selected_statistic_and_only_count_visible_series() {
    for view in ["grid", "overlay"] {
        for (mode, hits) in [("price", 1), ("range", 1), ("candles", 0)] {
            let s = study(
                &format!("group=world&mode={mode}&view={view}&goal=85"),
                "Aether",
                None,
            );
            let panel = s.sales(&prices(), None, None).unwrap();
            // The shared chart caps an ordinary candle overlay at one
            // visible market. Hidden series must not add qualifying hits.
            let count = if view == "overlay" && mode == "candles" {
                1
            } else {
                2
            };
            assert_eq!((panel.guide.hits, panel.guide.count), (hits, count));
            assert_eq!(panel.guide.positions.len(), panel.lanes.len());
        }
        let s = study(
            &format!("group=world&view={view}&goal=1&show=none,%2BGilgamesh"),
            "Aether",
            None,
        );
        let panel = s.sales(&prices(), None, None).unwrap();
        assert_eq!((panel.guide.hits, panel.guide.count), (0, 1));
        assert_eq!(panel.guide.outside(0), Some("Goal below chart"));
        assert!(!s.classic().contains("goal="));
        assert!(!s.compact().contains("goal="));
        assert!(!s.price_path().contains("goal="));
    }
}

#[test]
fn goal_does_not_round_an_average_into_a_match_or_count_empty_buckets() {
    let mut guide = super::goal::Guide::default();
    let mut series = prices();
    let sample = &mut series.series[0].buckets[0];
    sample.units = 1000;
    sample.gil = 85_001;
    guide.observe(ChartMode::Price, sample, 85);
    assert_eq!((guide.hits, guide.count), (0, 1));
    sample.gil = 85_000;
    guide.observe(ChartMode::Price, sample, 85);
    sample.sales = 0;
    guide.observe(ChartMode::Price, sample, 85);
    assert_eq!((guide.hits, guide.count), (1, 2));
}

#[test]
fn listing_as_goal_keeps_the_date_window_and_selects_the_clicked_quality() {
    let old = Query::parse(
        &"/?quality=hq&view=depth&mode=density&period=7&page=2&overlays=percent"
            .parse()
            .unwrap(),
    );
    let url = compare_listing(&old, false, 125);
    assert!(url.contains("goal=125") && url.contains("quality=nq") && url.contains("range=7d"));
    assert!(url.contains("view=overlay") && !url.contains("page=") && !url.contains("overlays="));
    let selected = |hq| {
        let link = compare_listing(&old, hq, 125);
        let q = link.trim_start_matches('?').split('#').next().unwrap();
        study(q, "Gilgamesh", None).quality
    };
    assert_eq!(selected(false), HqFilter::Nq);
    assert_eq!(selected(true), HqFilter::Hq);
}

#[test]
fn capped_and_hidden_series_do_not_leak_into_hover_or_totals() {
    for view in ["grid", "overlay"] {
        let s = study(
            &format!("group=world&mode=candles&view={view}&show=none,%2BGilgamesh"),
            "Aether",
            None,
        );
        let panel = s.sales(&prices(), None, None).unwrap();
        assert_eq!(panel.names, vec!["Gilgamesh"]);
        assert_eq!(panel.units, 7);
        assert_eq!(panel.average, Some(120));
        assert_eq!(
            panel.points[0].4,
            vec![vec![0, 12_000, 7, 3, 120, 129, 119, 122]]
        );
    }
    let s = study("group=world&mode=candles", "Aether", None);
    let panel = s.sales(&prices(), None, None).unwrap();
    assert_eq!(panel.sales, 3);
    assert_eq!(panel.names, vec!["Cactuar"]);
    assert!(panel.keys[1].suppressed);
    let s = study("group=world&mode=range", "Aether", None);
    let panel = s.sales(&prices(), None, None).unwrap();
    assert_eq!(panel.sales, 6);
    assert_eq!(panel.points[0].4.len(), 2);
    assert_eq!(panel.points[0].4[1][4..], [119, 120, 121]);
}
