//! Live reads and private calculations. The initial render is inert. A
//! refresh renders into its own scope so it cannot leak into a page preload
//! or overwrite a draft while the shopper is editing it.
use super::*;
use ::topcoat::{
    Result,
    context::{Cx, context},
    router::request,
    runtime::{Event, procedure, shard, signal},
    view::{HoistView, Unescaped, View, component, emit, live, view},
};
use ultros_api_types::{alert::baseline_is_usable, item_stats::ItemStatsVariant};
use ultros_app::i18n::{Locale, td_string};

fn reliable_median(rows: &[ItemStatsVariant], hq: bool) -> Option<u32> {
    rows.iter()
        .find(|row| row.hq == hq)
        .filter(|row| baseline_is_usable(row))
        .map(|row| row.p50_30d)
}

fn shard_locale(cx: &Cx, page_uri: Option<&Uri>) -> Locale {
    let req_headers = request::headers(cx);
    let mut query = page_uri
        .map(Query::parse)
        .unwrap_or_else(|| Query::parse(request::uri(cx)));
    if query.get("lang").is_empty() {
        let req_query = Query::parse(request::uri(cx));
        if !req_query.get("lang").is_empty() {
            query = req_query;
        } else if let Some(referer) = req_headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.parse::<Uri>().ok())
        {
            let ref_query = Query::parse(&referer);
            if !ref_query.get("lang").is_empty() {
                query = ref_query;
            }
        }
    }
    let region = ::topcoat::context::try_context::<String>(cx)
        .map(String::as_str)
        .unwrap_or("");
    i18n::resolve_locale(&query, req_headers, region)
}

#[allow(dead_code)]
#[component]
pub(super) async fn update_panel(cx: &Cx, kind: &'static str) -> Result<impl View> {
    Ok(view! { update_panel_in(kind: kind, locale: Locale::en) })
}

#[component]
pub(super) async fn update_panel_in(
    cx: &Cx,
    kind: &'static str,
    locale: Locale,
) -> Result<impl View> {
    let _ = locale;
    let address = signal(cx, String::new);
    let input = signal(cx, String::new);
    Ok(HoistView::new(view! {
        <div @address=$(|e:Event|address.set(e.data)) @options=$(|e:Event|input.set(e.data))>
            if kind=="pricing" {
                pricing(address:$(address.get()), quantities:$(input.get()))
            } else if kind=="book" {
                book(address:$(address.get()), mode:$(input.get()))
            } else if kind=="shopping" {
                shopping(address:$(address.get()), options:$(input.get()))
            } else if kind=="trip" {
                itinerary(address:$(address.get()),options:$(input.get()))
            } else if kind=="sellers" {
                sellers(address:$(address.get()), viewer:$(input.get()))
            } else {
                sales(market:$(address.get()))
            }
        </div>
    }))
}

// The only unescaped values are already-rendered Topcoat views. A lost
// permission must clear private views, while a pricing failure leaves the
// last good quote intact.
#[component]
async fn snapshot(cx: &Cx, html: Option<String>, denied: bool) -> Result<impl View> {
    Ok(view! {
        if let Some(html)=html {
            <div data-snapshot="ready">(Unescaped::new_unchecked(html))</div>
        } else {
            <div data-snapshot=(if denied {"denied"} else {"unavailable"})></div>
        }
    })
}

pub(super) fn address(raw: &str) -> Option<Uri> {
    if raw.len() > 32768 || !raw.starts_with('/') || raw.starts_with("//") {
        return None;
    }
    raw.parse().ok()
}

async fn price(cx: &Cx, path: &str, quantities: &str) -> Option<String> {
    let uri = address(path)?;
    let state = context::<WebState>(cx);
    let parts = uri.path().split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["", "market-beta", "inventory", kind] if quantities.len() <= 128 * 1024 => {
            inventory::quote(
                state,
                context::<SsrApi>(cx),
                kind,
                &uri,
                request::headers(cx),
                serde_json::from_str(quantities).ok()?,
            )
            .await
        }
        ["", "market-beta", "recipe", id, "quote"] if quantities.len() <= 256 * 1024 => {
            planning::quote(
                state,
                id.parse().ok()?,
                request::headers(cx),
                &uri,
                serde_json::from_str(quantities).ok()?,
            )
            .await
        }
        _ => None,
    }
}

#[shard("/market-beta/pricing")]
pub(super) async fn pricing(cx: &Cx, address: String, quantities: String) -> Result<impl View> {
    let html = if address.is_empty() {
        None
    } else {
        Box::pin(price(cx, &address, &quantities)).await
    };
    Ok(view! { if !address.is_empty(){snapshot(html:html,denied:false)} })
}

#[shard("/market-beta/sales")]
pub(super) async fn sales(cx: &Cx, market: String) -> Result<impl View> {
    let html = if market.is_empty() {
        None
    } else {
        Box::pin(home::recent_in(
            context::<WebState>(cx),
            &market,
            shard_locale(cx, None),
        ))
        .await
    };
    Ok(view! { if !market.is_empty(){snapshot(html:html,denied:false)} })
}

pub(super) fn site<'a>(cx: &'a Cx, uri: &'a Uri, headers: &'a HeaderMap) -> Site<'a> {
    Site::from_request(
        context::<WebState>(cx),
        context::<SsrApi>(cx),
        context::<Option<UserData>>(cx).as_ref(),
        context::<String>(cx),
        uri,
        headers,
    )
}

async fn market_view(cx: &Cx, raw: &str, mode: &str) -> Option<String> {
    let uri = address(raw)?;
    if !matches!(mode, "book" | "recent") {
        return None;
    }
    let mut h = request::headers(cx).clone();
    h.insert("x-ultros-market", mode.parse().ok()?);
    let site = site(cx, &uri, &h);
    let parts = uri.path().trim_matches('/').split('/').collect::<Vec<_>>();
    let (world, id) = match parts.as_slice() {
        ["item", id] => (site.zone.as_str(), *id),
        ["item", world, id] => (*world, *id),
        _ => return None,
    };
    live_market::content(Box::pin(market::item(&site, world, id)).await).await
}

#[shard("/market-beta/market-book")]
pub(super) async fn book(cx: &Cx, address: String, mode: String) -> Result<impl View> {
    let html = Box::pin(market_view(cx, &address, &mode)).await;
    Ok(view! {if !address.is_empty(){snapshot(html:html,denied:true)}})
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRead {
    viewer: String,
    counts: bool,
    version: Option<String>,
}

fn list_access_denied(permission: anyhow::Result<ultros_api_types::list::ListPermission>) -> bool {
    use ultros_api_types::list::ListPermission;
    use ultros_db::lists::ListError;
    match permission {
        Ok(value) => value < ListPermission::Read,
        Err(error) => matches!(
            error.downcast_ref::<ListError>(),
            Some(ListError::NotFound | ListError::Forbidden(_))
        ),
    }
}

async fn list_view(cx: &Cx, raw: &str, options: &str, denied: &mut bool) -> Option<String> {
    let uri = address(raw)?;
    let opts: ListRead = serde_json::from_str(options).ok()?;
    let Some(user) = context::<Option<UserData>>(cx)
        .as_ref()
        .filter(|user| opts.viewer == user.id.to_string())
    else {
        *denied = true;
        return None;
    };
    let mut h = request::headers(cx).clone();
    h.insert("x-ultros-list", "snapshot".parse().ok()?);
    h.insert("x-ultros-viewer", opts.viewer.parse().ok()?);
    h.remove("x-ultros-trip");
    h.remove("x-ultros-list-version");
    if opts.counts {
        h.insert("x-ultros-trip", "counts".parse().ok()?);
    }
    if let Some(version) = opts.version {
        h.insert("x-ultros-list-version", version.parse().ok()?);
    }
    if !live_list::requested(uri.path(), &h) {
        return None;
    }
    let id = uri.path().trim_end_matches('/').strip_prefix("/list/")?;
    let site = site(cx, &uri, &h);
    let html = live_list::content(Box::pin(lists::detail(&site, user, id)).await).await;
    if html.is_none() {
        // The same missing render can mean revoked access or failed pricing.
        // Probe only on failure. An inconclusive lookup must retry the draft.
        *denied = list_access_denied(
            site.state
                .db
                .get_permission(id.parse().ok()?, user.id as i64)
                .await,
        );
    }
    html
}

#[shard("/market-beta/list/snapshot")]
pub(super) async fn shopping(cx: &Cx, address: String, options: String) -> Result<impl View> {
    let mut denied = false;
    let html = Box::pin(list_view(cx, &address, &options, &mut denied)).await;
    Ok(view! {if !address.is_empty(){snapshot(html:html,denied:denied)}})
}

#[shard("/market-beta/retainers/report")]
pub(super) async fn sellers(cx: &Cx, address: String, viewer: String) -> Result<impl View> {
    let mut denied = false;
    let mut html = None;
    if let Some(uri) = self::address(&address)
        && let Some(tab) = uri
            .path()
            .strip_prefix("/market-beta/retainers/")
            .and_then(|s| s.strip_suffix("/report"))
    {
        let current = *context::<Option<u64>>(cx);
        denied = match current {
            Some(id) => viewer != id.to_string(),
            None => viewer != "guest" || tab.parse::<i32>().is_err(),
        };
        if !denied {
            let locale = shard_locale(cx, Some(&uri));
            html = Box::pin(retainers::dashboard::refreshed(
                context::<WebState>(cx),
                current,
                tab,
                &Query::parse(&uri),
                locale,
            ))
            .await;
        }
    }
    Ok(view! {if !address.is_empty(){snapshot(html:html,denied:denied)}})
}

#[procedure("/market-beta/notification-count")]
pub(super) async fn badge(cx: &Cx, viewer: String) -> Result<(String, bool)> {
    let Some(current) = context::<Option<u64>>(cx).filter(|id| id.to_string() == viewer) else {
        return Ok(("changed".into(), false));
    };
    Ok(
        match context::<WebState>(cx)
            .db
            .notification_badge(current as i64)
            .await
        {
            Ok((unread, active)) => (unread.to_string(), active),
            Err(_) => ("retry".into(), false),
        },
    )
}

#[component]
pub(super) async fn median_panel(cx: &Cx, item: i32) -> Result<impl View> {
    let market = signal(cx, String::new);
    Ok(HoistView::new(view! {
        <div @market=$(|e:Event|market.set(e.data))>
            median(item:item,market:$(market.get()))
        </div>
    }))
}

#[shard("/market-beta/median")]
pub(super) async fn median(cx: &Cx, item: i32, market: String) -> Result<impl View> {
    Ok(view! {
        if !market.is_empty(){
            (live!{
                let locale = shard_locale(cx, None);
                let is_en = locale == Locale::en;
                let checking_label = if is_en {
                    "Checking 30-day sales…"
                } else {
                    td_string!(locale, market_loading_prices)
                };
                let median_prefix = td_string!(locale, median_label);
                let waiting_label = if is_en {
                    "Waiting for reliable sales"
                } else {
                    td_string!(locale, below_median_alert_baseline_thin)
                };
                let unavailable_label = if is_en {
                    "Median preview unavailable. You can still save the alert."
                } else {
                    td_string!(locale, market_history_unavailable)
                };
                let nq_label = td_string!(locale, lists_workspace_nq);
                let hq_label = td_string!(locale, lists_workspace_hq);
                emit!{ (checking_label) }?;
                let state=context::<WebState>(cx);
                let stats=if let Some(scope)=state.world_helper.lookup_world_by_name(&market)
                    && xiv_gen_db::data().items.contains_key(&xiv_gen::ItemId(item)){
                    state.market_client.item_stats_data(scope.get_name(),item).await.ok().filter(|s|s.item_id==item)
                }else{None};
                emit!{
                    if let Some(stats)=stats{
                        for hq in [false,true]{
                            <span data-hq=(hq.to_string())>
                                (if hq { hq_label } else { nq_label })" · "
                                if let Some(price)=reliable_median(&stats.variants,hq){
                                    (median_prefix)" "<span class="tc-gil" data-median=(price)>(i18n::gil_in(locale, price))</span>
                                    <span data-cap=""><span></span><span class="tc-gil"></span></span>
                                }else{(waiting_label)}
                            </span>
                        }
                    }else{(unavailable_label)}
                }
            })
        }
    })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    viewer: String,
    version: String,
    skip: Vec<String>,
    proposed: Option<live_list::TravelProposal>,
}

async fn review(
    cx: &Cx,
    raw: &str,
    options: &str,
) -> std::result::Result<String, axum::http::StatusCode> {
    use axum::http::StatusCode;
    let uri = address(raw).ok_or(StatusCode::BAD_REQUEST)?;
    let id = uri
        .path()
        .strip_prefix("/list/")
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|id| *id > 0)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let Review {
        viewer,
        version,
        skip,
        proposed,
    } = serde_json::from_str(options).map_err(|_| StatusCode::BAD_REQUEST)?;
    let user = context::<Option<u64>>(cx)
        .filter(|id| id.to_string() == viewer)
        .ok_or(StatusCode::FORBIDDEN)?;
    let locale = shard_locale(cx, Some(&uri));
    live_list::review_trip(
        context::<WebState>(cx),
        user,
        id,
        &uri,
        request::headers(cx),
        &version,
        skip,
        proposed,
        locale,
    )
    .await
}

#[shard("/market-beta/list/itinerary")]
pub(super) async fn itinerary(cx: &Cx, address: String, options: String) -> Result<impl View> {
    use axum::http::StatusCode;
    let result = Box::pin(review(cx, &address, &options)).await;
    Ok(view! {
        if !address.is_empty(){
            match result {
                Ok(html)=>{snapshot(html:Some(html),denied:false)}
                Err(StatusCode::FORBIDDEN)=>{<div data-snapshot="denied"></div>}
                Err(StatusCode::CONFLICT)=>{<div data-snapshot="changed"></div>}
                Err(StatusCode::BAD_REQUEST)=>{<div data-snapshot="invalid"></div>}
                Err(_)=>{<div data-snapshot="unavailable"></div>}
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ultros_api_types::{alert::BELOW_MEDIAN_MIN_SAMPLES, trends::ConfidenceBand};

    #[test]
    fn missing_list_render_requires_a_definitive_denial() {
        use ultros_api_types::list::ListPermission;
        use ultros_db::lists::ListError;
        for permission in [
            ListPermission::Read,
            ListPermission::Write,
            ListPermission::Owner,
        ] {
            assert!(!list_access_denied(Ok(permission)));
        }
        assert!(!list_access_denied(Err(anyhow::anyhow!("pool timeout"))));
        assert!(list_access_denied(Ok(ListPermission::None)));
        assert!(list_access_denied(Err(ListError::NotFound.into())));
        assert!(list_access_denied(Err(ListError::Forbidden("read").into())));
    }

    #[test]
    fn preview_requires_a_reliable_baseline_of_the_same_quality() {
        let nq = ItemStatsVariant {
            hq: false,
            sample_size_30d: 100,
            cleaned_sample_size_30d: BELOW_MEDIAN_MIN_SAMPLES,
            vwap_30d: 0,
            p50_30d: 101,
            confidence_band: ConfidenceBand::Unknown,
            launder_suspicion: 0.0,
        };
        let hq = ItemStatsVariant {
            hq: true,
            p50_30d: 500,
            ..nq.clone()
        };
        assert_eq!(reliable_median(std::slice::from_ref(&nq), true), None);
        let mut rows = [nq, hq];
        assert_eq!(reliable_median(&rows, false), Some(101));
        assert_eq!(reliable_median(&rows, true), Some(500));
        rows[1].confidence_band = ConfidenceBand::Unusable;
        assert_eq!(reliable_median(&rows, true), None);
        rows[1].confidence_band = ConfidenceBand::High;
        rows[1].p50_30d = 0;
        assert_eq!(reliable_median(&rows, true), None);
        rows[1].p50_30d = 500;
        rows[1].cleaned_sample_size_30d -= 1;
        assert_eq!(reliable_median(&rows, true), None);
    }

    #[test]
    fn snapshot_paths_stay_local_and_bounded() {
        for raw in [
            "",
            "//example.org/item/5057",
            "https://example.org/",
            "/item/1\n",
            "item/5057",
        ] {
            assert!(address(raw).is_none());
        }
        assert!(address(&format!("/list/1?q={}", "x".repeat(32768))).is_none());
        assert!(address("/item/Gilgamesh/5057?quality=hq").is_some());
    }
}
