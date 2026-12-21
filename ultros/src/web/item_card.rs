use std::sync::{Arc, OnceLock};

use super::{PriceSeriesArgs, build_price_series, error::WebError};
use anyhow::{Result, anyhow};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::IntoResponse,
};
use resvg::{
    tiny_skia,
    usvg::{self, Options},
};
use ultros_api_types::{
    price_series::{HqFilter, SeriesGroup},
    world_helper::WorldHelper,
};
use ultros_charts::charts::price_history::{PriceChartOptions, build_price_history_scene};
use ultros_charts::svg::scene_to_svg;
use ultros_db::world_data::world_cache::WorldCache;
use xiv_gen::Item;

/// Window shown by the Discord bot's explicit price-history command.
const HISTORY_WINDOW_DAYS: i64 = 30;

/// Renders the live chart used only by the Discord bot's explicit history
/// command. Unlike the social item card, this image is expected to be a point-
/// in-time view of market data.
///
/// Returns [`WebError`], **not** `anyhow::Result`: `build_price_series` hands
/// back a typed [`WebError::ClickHouse`], which must not be flattened into the
/// generic anyhow variant before the handler can report it.
pub(crate) async fn generate_price_history_chart(
    analytics: &crate::analytics::AnalyticsBackend,
    world_cache: &WorldCache,
    world_helper: &WorldHelper,
    item: &'static Item,
    world: &str,
) -> Result<Vec<u8>, WebError> {
    let to = chrono::Utc::now();
    let from = to - chrono::Duration::days(HISTORY_WINDOW_DAYS);
    let series = build_price_series(
        analytics,
        world_cache,
        PriceSeriesArgs {
            buckets_only: false,
            against: None,
            world,
            item_id: item.key_id.0,
            from,
            to,
            group: SeriesGroup::World,
            hq: HqFilter::Any,
            bucket: None,
        },
    )
    .await?;
    let scene = build_price_history_scene(
        world_helper,
        &series,
        &PriceChartOptions {
            title: Some(format!("{} - Sale History", item.name)),
            icon_data_uri: ultros_charts::item_icon_data_uri(item.key_id.0),
            ..Default::default()
        },
    );
    Ok(svg_to_png(&scene_to_svg(&scene))?)
}

/// System-font resolver shared by every social-card render.
///
/// usvg 0.51 moved font lookup out of `Options::fontdb` and behind the
/// `FontResolver` trait, which `Resolvers` borrows. `FontdbResolver::system()`
/// is the like-for-like replacement for the old
/// `fontdb::Database::load_system_fonts()` call: it builds the same database,
/// just lazily on the first glyph. The `OnceLock` keeps that scan to once per
/// process, as the old `Arc<Database>` cache did.
fn font_resolver() -> &'static usvg::FontdbResolver {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(usvg::FontdbResolver::system)
}

fn svg_to_png(svg: &str) -> Result<Vec<u8>> {
    let opt = Options::default();
    let resolvers = usvg::Resolvers {
        font: font_resolver(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt, &resolvers)?;
    let pixmap_size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(pixmap_size.width(), pixmap_size.height())
        .ok_or(anyhow!("failed to make pixmap"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    Ok(pixmap.encode_png()?)
}

#[axum_macros::debug_handler(state = super::WebState)]
pub(crate) async fn item_card(
    Path((world, item_id)): Path<(String, i32)>,
    State(world_helper): State<Arc<WorldHelper>>,
) -> Result<impl IntoResponse, WebError> {
    // Existing shares and download links keep returning a PNG. Route them
    // through the same bounded renderer/cache as the locale-explicit URLs.
    super::social_card::social_card(
        Path(("en".into(), "item".into(), item_id.to_string())),
        Query(super::social_card::SocialCardQuery { world: Some(world) }),
        State(world_helper),
        HeaderMap::new(),
    )
    .await
}
