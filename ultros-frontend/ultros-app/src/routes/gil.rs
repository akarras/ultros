use std::collections::HashSet;

use leptos::prelude::*;
use leptos_i18n::I18nContext;
use thousands::Separable;
use ultros_api_types::{
    gil::{
        GilCategory, GilCharacterSummary, GilConsentUpdate, GilDashboardResponse, GilLedgerEvent,
        GilOverview, GilSaleSource, GilTimeframe,
    },
    world_helper::AnySelector,
};
use ultros_charts::{
    charts::gil_history::{GilChartOptions, build_gil_balance_chart, build_gil_daily_net_chart},
    components::{color_attr, scene_view},
};
use xiv_gen::ItemId;

use crate::{
    api::{
        delete_all_gil_history_with_viewer, get_gil_dashboard_with_viewer, get_gil_overview,
        get_login, update_gil_character_consent_with_viewer,
    },
    components::{
        app_link::AppLink,
        gil::GilIcon,
        item_icon::ItemIcon,
        meta::{MetaDescription, MetaRobotsNoIndex, MetaTitle},
        skeleton::BoxSkeleton,
        tool_help::{ActionableEmptyState, ToolHeader},
        world_name::WorldName,
    },
    global_state::{labs::use_dalamud_labs, xiv_data::tracked_data},
    i18n::*,
};
use ultros_api_types::icon_size::IconSize;

pub(crate) fn format_gil_i64(amount: i64) -> String {
    amount.separate_with_commas()
}

pub(crate) fn format_signed_gil(amount: i64) -> String {
    if amount > 0 {
        format!("+{}", amount.separate_with_commas())
    } else if amount < 0 {
        format!("-{}", amount.unsigned_abs().separate_with_commas())
    } else {
        "0".to_string()
    }
}

fn signed_gil_class(amount: i64) -> &'static str {
    if amount > 0 {
        "text-emerald-400"
    } else if amount < 0 {
        "text-negative"
    } else {
        "text-[color:var(--color-text-muted)]"
    }
}

fn category_label(i18n: I18nContext<Locale, I18nKeys>, category: GilCategory) -> &'static str {
    match category {
        GilCategory::RetainerSale => t_string!(i18n, gil_cat_retainer_sale),
        GilCategory::MarketPurchase => t_string!(i18n, gil_cat_market_purchase),
        GilCategory::VendorBuy => t_string!(i18n, gil_cat_vendor_buy),
        GilCategory::VendorSell => t_string!(i18n, gil_cat_vendor_sell),
        GilCategory::Teleport => t_string!(i18n, gil_cat_teleport),
        GilCategory::Repair => t_string!(i18n, gil_cat_repair),
        GilCategory::Meld => t_string!(i18n, gil_cat_meld),
        GilCategory::QuestDuty => t_string!(i18n, gil_cat_quest_duty),
        GilCategory::Trade => t_string!(i18n, gil_cat_trade),
        GilCategory::Mail => t_string!(i18n, gil_cat_mail),
        GilCategory::RetainerTransfer => t_string!(i18n, gil_cat_retainer_transfer),
        GilCategory::FcChest => t_string!(i18n, gil_cat_fc_chest),
        GilCategory::Other => t_string!(i18n, gil_cat_other),
    }
}

fn range_label(i18n: I18nContext<Locale, I18nKeys>, range: GilTimeframe) -> &'static str {
    match range {
        GilTimeframe::Day => t_string!(i18n, gil_range_24h),
        GilTimeframe::Week => t_string!(i18n, gil_range_7d),
        GilTimeframe::Month => t_string!(i18n, gil_range_30d),
        GilTimeframe::Quarter => t_string!(i18n, gil_range_90d),
        GilTimeframe::Year => t_string!(i18n, gil_range_1y),
        GilTimeframe::All => t_string!(i18n, gil_range_all),
    }
}

/// Summary card shown on `/profile` whenever Dalamud Labs is enabled or the
/// signed-in user already has synced gil data.
#[component]
pub fn ProfileGilSummaryCard() -> impl IntoView {
    let i18n = use_i18n();
    let (dalamud_labs, _) = use_dalamud_labs();
    let overview = Resource::new_blocking(|| (), |_| async { get_gil_overview().await.ok() });

    view! {
        <Suspense fallback=|| ()>
            {move || {
                let data = overview.get().flatten();
                let has_data = data.as_ref().is_some_and(|d| d.has_data);
                if !has_data && !dalamud_labs.get() {
                    return None;
                }
                Some(match data {
                    Some(summary) if summary.has_data => {
                        let count = summary
                            .characters
                            .iter()
                            .filter(|c| c.last_observed_at.is_some())
                            .count();
                        let pocket = format_gil_i64(summary.pocket_gil);
                        let retainers = format_gil_i64(summary.retainer_gil);
                        view! {
                            <section class="panel p-6 rounded-xl space-y-4" data-testid="profile-gil-summary">
                                <div class="flex flex-wrap items-center justify-between gap-3">
                                    <div>
                                        <h2 class="text-2xl font-bold text-[color:var(--brand-fg)]">
                                            {t!(i18n, gil_profile_heading)}
                                        </h2>
                                        <p class="text-sm text-[color:var(--color-text-muted)]">
                                            {t!(i18n, gil_profile_characters_tracked, count = count)}
                                        </p>
                                    </div>
                                    <AppLink href="/profile/gil" attr:class="btn-primary inline-flex">
                                        {t!(i18n, gil_profile_view_dashboard)}
                                    </AppLink>
                                </div>
                                <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-4">
                                    <div class="p-4 rounded-lg bg-brand-950/30 border border-white/10">
                                        <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                                            {t!(i18n, gil_total_liquid)}
                                        </div>
                                        <div class="mt-1 flex items-center gap-1.5 text-2xl font-bold tabular-nums">
                                            <GilIcon />
                                            <span>{format_gil_i64(summary.total_gil)}</span>
                                        </div>
                                        <div class="mt-1 text-xs text-[color:var(--color-text-muted)] tabular-nums">
                                            {t!(i18n, gil_pocket_retainers, pocket = pocket, retainers = retainers)}
                                        </div>
                                    </div>
                                    <div class="p-4 rounded-lg bg-brand-950/30 border border-white/10">
                                        <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                                            {move || t!(i18n, gil_net_period, range = range_label(i18n, GilTimeframe::Day))}
                                        </div>
                                        <div class=format!("mt-1 text-xl font-bold tabular-nums {}", signed_gil_class(summary.net_24h))>
                                            {format_signed_gil(summary.net_24h)}
                                        </div>
                                    </div>
                                    <div class="p-4 rounded-lg bg-brand-950/30 border border-white/10">
                                        <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                                            {move || t!(i18n, gil_net_period, range = range_label(i18n, GilTimeframe::Week))}
                                        </div>
                                        <div class=format!("mt-1 text-xl font-bold tabular-nums {}", signed_gil_class(summary.net_7d))>
                                            {format_signed_gil(summary.net_7d)}
                                        </div>
                                    </div>
                                    <div class="p-4 rounded-lg bg-brand-950/30 border border-white/10">
                                        <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                                            {move || t!(i18n, gil_net_period, range = range_label(i18n, GilTimeframe::Month))}
                                        </div>
                                        <div class=format!("mt-1 text-xl font-bold tabular-nums {}", signed_gil_class(summary.net_30d))>
                                            {format_signed_gil(summary.net_30d)}
                                        </div>
                                    </div>
                                </div>
                            </section>
                        }
                        .into_any()
                    }
                    _ => view! {
                        <section class="panel p-6 rounded-xl space-y-3" data-testid="profile-gil-empty">
                            <div class="flex flex-wrap items-center justify-between gap-3">
                                <h2 class="text-2xl font-bold text-[color:var(--brand-fg)]">
                                    {t!(i18n, gil_profile_heading)}
                                </h2>
                                <div class="flex flex-wrap gap-2">
                                    <a href="/plugin" rel="external" class="btn-secondary inline-flex">
                                        {t!(i18n, gil_profile_connect_plugin)}
                                    </a>
                                    <AppLink href="/profile/gil" attr:class="btn-primary inline-flex">
                                        {t!(i18n, gil_profile_view_dashboard)}
                                    </AppLink>
                                </div>
                            </div>
                            <p class="text-sm text-[color:var(--color-text-muted)]">
                                {t!(i18n, gil_profile_empty_hint)}
                            </p>
                        </section>
                    }
                    .into_any(),
                })
            }}
        </Suspense>
    }
}

type ConsentAction = Action<(u64, i64, GilConsentUpdate), crate::error::AppResult<GilOverview>>;

#[component]
pub fn GilDashboard() -> impl IntoView {
    let i18n = use_i18n();
    let login = Resource::new(|| (), |_| async { get_login().await.ok() });
    let range = RwSignal::new(GilTimeframe::Month);
    let selected_character = RwSignal::<Option<i64>>::new(None);
    let include_transfers = RwSignal::new(false);
    let event_limit = RwSignal::new(50_i64);
    let refresh_tick = RwSignal::new(0_u32);

    let hidden_series = RwSignal::<Vec<String>>::new(Vec::new());
    let show_account_total = RwSignal::new(true);
    let expanded_chars = RwSignal::<HashSet<String>>::new(HashSet::new());
    let confirming_delete_char = RwSignal::<Option<String>>::new(None);
    let confirming_delete_all = RwSignal::new(false);
    let ledger_category_filter = RwSignal::<Option<GilCategory>>::new(None);
    let ledger_search = RwSignal::new(String::new());
    let action_error = RwSignal::<Option<String>>::new(None);

    // Use the viewer captured by the rendered controls. A different tab may
    // have changed the session since the player opened the confirmation.
    let consent_action = Action::new(move |input: &(u64, i64, GilConsentUpdate)| {
        let (viewer, char_id, update) = input.clone();
        async move { update_gil_character_consent_with_viewer(Some(viewer), char_id, update).await }
    });
    let delete_all_action = Action::new(move |&viewer: &u64| async move {
        delete_all_gil_history_with_viewer(Some(viewer)).await
    });

    Effect::new(move |_| {
        if let Some(res) = consent_action.value().get() {
            match res {
                Ok(_) => {
                    action_error.set(None);
                    confirming_delete_char.set(None);
                    refresh_tick.update(|v| *v = v.wrapping_add(1));
                }
                Err(err) => action_error.set(Some(err.to_string())),
            }
        }
    });
    Effect::new(move |_| {
        if let Some(res) = delete_all_action.value().get() {
            match res {
                Ok(_) => {
                    action_error.set(None);
                    confirming_delete_all.set(false);
                    selected_character.set(None);
                    refresh_tick.update(|v| *v = v.wrapping_add(1));
                }
                Err(err) => action_error.set(Some(err.to_string())),
            }
        }
    });

    let dashboard = Resource::new(
        move || {
            (
                login.get().flatten().map(|user| user.id),
                range.get(),
                selected_character.get(),
                include_transfers.get(),
                event_limit.get(),
                refresh_tick.get(),
            )
        },
        move |(viewer, range, char_id, transfers, limit, _)| async move {
            let viewer = viewer?;
            Some(
                get_gil_dashboard_with_viewer(Some(viewer), range, char_id, transfers, limit, 0)
                    .await,
            )
        },
    );

    view! {
        <MetaTitle title=move || t_string!(i18n, gil_tracker_meta_title).to_string() />
        <MetaDescription text=move || t_string!(i18n, gil_tracker_summary).to_string() />
        <MetaRobotsNoIndex />
        <div class="main-content p-2 sm:p-6">
            <div class="space-y-6">
                {move || view! {
                    <ToolHeader
                        title=t_string!(i18n, gil_tracker_title).to_string()
                        summary=t_string!(i18n, gil_tracker_summary).to_string()
                        context=t_string!(i18n, gil_privacy_note).to_string()
                    />
                }}

                <Suspense fallback=move || view! { <BoxSkeleton rows=4 /> }>
                    {move || match login.get() {
                        None => view! { <BoxSkeleton rows=4 /> }.into_any(),
                        Some(None) => view! {
                            <ActionableEmptyState
                                title=t_string!(i18n, gil_signin_title).to_string()
                                body=t_string!(i18n, gil_signin_body).to_string()
                                action_href="/login?next=/profile/gil"
                                action_label=t_string!(i18n, sign_in_discord).to_string()
                                action_external=true
                            />
                        }
                        .into_any(),
                        Some(Some(user)) => view! {
                            <Transition fallback=move || view! { <BoxSkeleton rows=5 /> }>
                                {move || match dashboard.get().flatten() {
                                    None => view! { <BoxSkeleton rows=5 /> }.into_any(),
                                    Some(Err(err)) => view! {
                                        <div class="panel p-6 rounded-xl text-negative" role="alert">
                                            {err.to_string()}
                                        </div>
                                    }
                                    .into_any(),
                                    Some(Ok(data)) if !data.has_data && data.characters.is_empty() => view! {
                                        <ActionableEmptyState
                                            title=t_string!(i18n, gil_empty_title).to_string()
                                            body=t_string!(i18n, gil_empty_body).to_string()
                                            action_href="/plugin"
                                            action_label=t_string!(i18n, gil_profile_connect_plugin).to_string()
                                            action_external=true
                                        />
                                    }
                                    .into_any(),
                                    Some(Ok(data)) => render_dashboard_body(
                                        i18n,
                                        user.id,
                                        data,
                                        range,
                                        selected_character,
                                        include_transfers,
                                        event_limit,
                                        refresh_tick,
                                        hidden_series,
                                        show_account_total,
                                        expanded_chars,
                                        confirming_delete_char,
                                        confirming_delete_all,
                                        ledger_category_filter,
                                        ledger_search,
                                        action_error,
                                        consent_action,
                                        delete_all_action,
                                    )
                                    .into_any(),
                                }}
                            </Transition>
                        }
                        .into_any(),
                    }}
                </Suspense>
            </div>
        </div>
    }
}

#[allow(clippy::too_many_arguments)]
fn render_dashboard_body(
    i18n: I18nContext<Locale, I18nKeys>,
    viewer: u64,
    data: GilDashboardResponse,
    range: RwSignal<GilTimeframe>,
    selected_character: RwSignal<Option<i64>>,
    include_transfers: RwSignal<bool>,
    event_limit: RwSignal<i64>,
    refresh_tick: RwSignal<u32>,
    hidden_series: RwSignal<Vec<String>>,
    show_account_total: RwSignal<bool>,
    expanded_chars: RwSignal<HashSet<String>>,
    confirming_delete_char: RwSignal<Option<String>>,
    confirming_delete_all: RwSignal<bool>,
    ledger_category_filter: RwSignal<Option<GilCategory>>,
    ledger_search: RwSignal<String>,
    action_error: RwSignal<Option<String>>,
    consent_action: ConsentAction,
    delete_all_action: Action<u64, crate::error::AppResult<GilOverview>>,
) -> impl IntoView {
    let characters_for_select = data.characters.clone();
    let characters_for_table = data.characters.clone();
    let account_series = StoredValue::new(data.account_series.clone());
    let character_series = StoredValue::new(data.character_series.clone());
    let daily_net_scene = build_gil_daily_net_chart(&data.daily_net, &GilChartOptions::default());
    let has_daily_bars = !data.daily_net.is_empty();
    let categories = data.categories.clone();
    let max_cat_vol = categories
        .iter()
        .map(|c| c.earned.max(c.spent))
        .max()
        .unwrap_or(1)
        .max(1);
    let events = StoredValue::new(data.events.clone());
    let has_more_events = data.has_more_events;

    let pocket_str = format_gil_i64(data.pocket_gil);
    let retainers_str = format_gil_i64(data.retainer_gil);
    let current_range = data.range;

    view! {
        <div class="space-y-6" data-testid="gil-dashboard">
            // Controls bar
            <div class="panel p-4 rounded-xl flex flex-wrap items-center justify-between gap-3">
                <div class="flex flex-wrap items-center gap-1.5" role="group" aria-label=move || t_string!(i18n, gil_timeframe_aria)>
                    {GilTimeframe::ALL.iter().copied().map(|tf| {
                        let active = move || range.get() == tf;
                        view! {
                            <button
                                type="button"
                                class=move || if active() {
                                    "px-3 py-1.5 rounded-lg text-sm font-semibold bg-brand-700/60 text-white border border-brand-400/50"
                                } else {
                                    "px-3 py-1.5 rounded-lg text-sm text-gray-300 bg-brand-950/40 hover:bg-brand-900/40 border border-white/10"
                                }
                                on:click=move |_| {
                                    range.set(tf);
                                    event_limit.set(50);
                                }
                            >
                                {move || range_label(i18n, tf)}
                            </button>
                        }
                    }).collect_view()}
                </div>

                <div class="flex flex-wrap items-center gap-3">
                    <select
                        class="input text-sm py-1.5 px-3"
                        aria-label=move || t_string!(i18n, gil_col_character)
                        on:change=move |ev| {
                            let val = event_target_value(&ev);
                            selected_character.set(val.parse::<i64>().ok());
                            event_limit.set(50);
                        }
                    >
                        <option value="" selected=move || selected_character.get().is_none()>
                            {t!(i18n, gil_all_characters)}
                        </option>
                        {characters_for_select.into_iter().map(|ch| {
                            let id_str = ch.id.clone();
                            let id_num = ch.id.parse::<i64>().ok();
                            view! {
                                <option
                                    value=id_str
                                    selected=move || selected_character.get() == id_num
                                >
                                    {ch.name}
                                </option>
                            }
                        }).collect_view()}
                    </select>

                    <label class="inline-flex items-center gap-2 text-sm cursor-pointer select-none">
                        <input
                            type="checkbox"
                            prop:checked=move || include_transfers.get()
                            on:change=move |ev| {
                                include_transfers.set(event_target_checked(&ev));
                                event_limit.set(50);
                            }
                        />
                        <span>{t!(i18n, gil_show_transfers)}</span>
                    </label>

                    <button
                        type="button"
                        class="btn-secondary text-sm py-1.5 px-3"
                        on:click=move |_| refresh_tick.update(|v| *v = v.wrapping_add(1))
                    >
                        {t!(i18n, gil_refresh)}
                    </button>
                </div>
            </div>

            {move || action_error.get().map(|msg| view! {
                <div class="p-4 rounded-xl bg-red-900/20 border border-red-800/30 text-negative" role="alert">
                    {msg}
                </div>
            })}

            // KPI strip
            <div class="grid grid-cols-1 sm:grid-cols-2 xl:grid-cols-4 gap-4">
                <div class="panel p-5 rounded-xl">
                    <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                        {t!(i18n, gil_total_liquid)}
                    </div>
                    <div class="mt-2 flex items-center gap-2 text-2xl font-bold tabular-nums">
                        <GilIcon />
                        <span>{format_gil_i64(data.total_gil)}</span>
                    </div>
                    <div class="mt-1 text-xs text-[color:var(--color-text-muted)] tabular-nums">
                        {t!(i18n, gil_pocket_retainers, pocket = pocket_str, retainers = retainers_str)}
                    </div>
                </div>

                <div class="panel p-5 rounded-xl">
                    <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                        {move || t!(i18n, gil_net_period, range = range_label(i18n, current_range))}
                    </div>
                    <div class=format!("mt-2 text-2xl font-bold tabular-nums {}", signed_gil_class(data.period_net))>
                        {format_signed_gil(data.period_net)}
                    </div>
                </div>

                <div class="panel p-5 rounded-xl">
                    <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                        {t!(i18n, gil_gross_in_out)}
                    </div>
                    <div class="mt-2 flex flex-wrap items-baseline gap-x-3 gap-y-1 text-lg font-bold tabular-nums">
                        <span class="text-emerald-400">"+"{format_gil_i64(data.period_earned)}</span>
                        <span class="text-negative">"-"{format_gil_i64(data.period_spent)}</span>
                    </div>
                </div>

                <div class="panel p-5 rounded-xl">
                    <div class="text-xs uppercase tracking-wide text-[color:var(--color-text-muted)]">
                        {t!(i18n, gil_daily_avg)}
                    </div>
                    <div class=format!("mt-2 text-2xl font-bold tabular-nums {}", signed_gil_class(data.daily_avg_net))>
                        {format_signed_gil(data.daily_avg_net)}
                    </div>
                </div>
            </div>

            // Charts row
            <div class="grid grid-cols-1 xl:grid-cols-2 gap-6">
                <section class="panel p-5 rounded-xl space-y-4">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <h2 class="text-lg font-bold">{t!(i18n, gil_balance_chart_title)}</h2>
                    </div>
                    {move || {
                        let hidden = hidden_series.get();
                        let show_total = show_account_total.get();
                        let model = account_series.with_value(|acct| {
                            character_series.with_value(|chars| {
                                build_gil_balance_chart(
                                    acct,
                                    chars,
                                    &hidden,
                                    show_total,
                                    &GilChartOptions::default(),
                                )
                            })
                        });
                        let view_box = format!("0 0 {} {}", model.scene.width, model.scene.height);
                        let legend = model.legend.clone();
                        view! {
                            <div class="space-y-3">
                                <div class="flex flex-wrap gap-2 text-xs">
                                    <button
                                        type="button"
                                        class=move || if show_account_total.get() {
                                            "inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-brand-900/50 border border-yellow-400/50 text-white"
                                        } else {
                                            "inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-brand-950/30 border border-white/10 text-gray-400 line-through"
                                        }
                                        on:click=move |_| show_account_total.update(|v| *v = !*v)
                                    >
                                        <span class="w-2.5 h-2.5 rounded-full" style="background-color: #facc15;"></span>
                                        <span>{t!(i18n, gil_account_total)}</span>
                                    </button>
                                    {legend.into_iter().map(|entry| {
                                        let cid = entry.character_id.clone();
                                        let color_hex = color_attr(&entry.color);
                                        let is_hidden = entry.hidden;
                                        view! {
                                            <button
                                                type="button"
                                                class=if !is_hidden {
                                                    "inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-brand-900/40 border border-white/20 text-gray-100"
                                                } else {
                                                    "inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-brand-950/30 border border-white/10 text-gray-500 line-through"
                                                }
                                                on:click=move |_| {
                                                    hidden_series.update(|list| {
                                                        if let Some(pos) = list.iter().position(|x| x == &cid) {
                                                            list.remove(pos);
                                                        } else {
                                                            list.push(cid.clone());
                                                        }
                                                    });
                                                }
                                            >
                                                <span class="w-2.5 h-2.5 rounded-full" style=format!("background-color: {color_hex};")></span>
                                                <span>{entry.name}</span>
                                            </button>
                                        }
                                    }).collect_view()}
                                </div>
                                <svg
                                    viewBox=view_box
                                    class="w-full h-auto"
                                    role="img"
                                    aria-label=move || t_string!(i18n, gil_balance_chart_title)
                                >
                                    {scene_view(&model.scene)}
                                </svg>
                            </div>
                        }
                    }}
                </section>

                <section class="panel p-5 rounded-xl space-y-4">
                    <h2 class="text-lg font-bold">{t!(i18n, gil_daily_net_chart_title)}</h2>
                    {if has_daily_bars {
                        let view_box = format!("0 0 {} {}", daily_net_scene.width, daily_net_scene.height);
                        view! {
                            <svg
                                viewBox=view_box
                                class="w-full h-auto"
                                role="img"
                                aria-label=move || t_string!(i18n, gil_daily_net_chart_title)
                            >
                                {scene_view(&daily_net_scene)}
                            </svg>
                        }
                        .into_any()
                    } else {
                        view! {
                            <p class="text-sm text-[color:var(--color-text-muted)] py-12 text-center">
                                {t!(i18n, gil_no_transactions)}
                            </p>
                        }
                        .into_any()
                    }}
                </section>
            </div>

            // Category income & expense breakdown
            <section class="panel p-5 rounded-xl space-y-4">
                <h2 class="text-lg font-bold">{t!(i18n, gil_category_breakdown_title)}</h2>
                {if categories.is_empty() {
                    view! {
                        <p class="text-sm text-[color:var(--color-text-muted)]">
                            {t!(i18n, gil_no_transactions)}
                        </p>
                    }
                    .into_any()
                } else {
                    view! {
                        <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                            {categories.into_iter().map(|cat| {
                                let earned_pct = ((cat.earned as f64 / max_cat_vol as f64) * 100.0).clamp(0.0, 100.0);
                                let spent_pct = ((cat.spent as f64 / max_cat_vol as f64) * 100.0).clamp(0.0, 100.0);
                                view! {
                                    <div class="p-3 rounded-lg bg-brand-950/30 border border-white/10 space-y-2">
                                        <div class="flex items-center justify-between gap-2 text-sm">
                                            <span class="font-semibold">
                                                {move || category_label(i18n, cat.category)}
                                                <span class="ml-2 text-xs text-[color:var(--color-text-muted)]">
                                                    "("{cat.count}")"
                                                </span>
                                            </span>
                                            <span class=format!("font-bold tabular-nums {}", signed_gil_class(cat.net))>
                                                {format_signed_gil(cat.net)}
                                            </span>
                                        </div>
                                        <div class="space-y-1">
                                            {(cat.earned > 0).then(|| view! {
                                                <div class="flex items-center gap-2 text-xs tabular-nums">
                                                    <div class="flex-1 h-2 rounded bg-white/5 overflow-hidden">
                                                        <div class="h-full bg-emerald-400/80 rounded" style=format!("width: {earned_pct:.1}%;")></div>
                                                    </div>
                                                    <span class="w-24 text-right text-emerald-400">"+"{format_gil_i64(cat.earned)}</span>
                                                </div>
                                            })}
                                            {(cat.spent > 0).then(|| view! {
                                                <div class="flex items-center gap-2 text-xs tabular-nums">
                                                    <div class="flex-1 h-2 rounded bg-white/5 overflow-hidden">
                                                        <div class="h-full bg-orange-500/80 rounded" style=format!("width: {spent_pct:.1}%;")></div>
                                                    </div>
                                                    <span class="w-24 text-right text-negative">"-"{format_gil_i64(cat.spent)}</span>
                                                </div>
                                            })}
                                        </div>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }
                    .into_any()
                }}
            </section>

            // Per-character breakdown table
            <section class="panel p-5 rounded-xl space-y-4">
                <h2 class="text-lg font-bold">{t!(i18n, gil_characters_heading)}</h2>
                <div class="overflow-x-auto">
                    <table class="w-full text-sm text-left">
                        <thead class="text-xs uppercase text-[color:var(--color-text-muted)] border-b border-white/10">
                            <tr>
                                <th class="px-3 py-2">{t!(i18n, gil_col_character)}</th>
                                <th class="px-3 py-2">{t!(i18n, gil_col_world)}</th>
                                <th class="px-3 py-2 text-right">{t!(i18n, gil_col_pocket)}</th>
                                <th class="px-3 py-2 text-right">{t!(i18n, gil_col_retainers)}</th>
                                <th class="px-3 py-2 text-right">{t!(i18n, gil_col_total)}</th>
                                <th class="px-3 py-2 text-right">{t!(i18n, gil_col_period_net)}</th>
                                <th class="px-3 py-2">{t!(i18n, gil_col_last_sync)}</th>
                                <th class="px-3 py-2 text-right">{t!(i18n, gil_col_actions)}</th>
                            </tr>
                        </thead>
                        <tbody class="divide-y divide-white/5">
                            {characters_for_table.into_iter().map(|ch| {
                                render_character_row(
                                    i18n,
                                    viewer,
                                    ch,
                                    expanded_chars,
                                    confirming_delete_char,
                                    consent_action,
                                )
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            </section>

            // Filterable transaction ledger
            <section class="panel p-5 rounded-xl space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <h2 class="text-lg font-bold">{t!(i18n, gil_ledger_heading)}</h2>
                    <div class="flex flex-wrap items-center gap-2">
                        <select
                            class="input text-sm py-1.5 px-3"
                            aria-label=move || t_string!(i18n, gil_col_category)
                            on:change=move |ev| {
                                let val = event_target_value(&ev);
                                ledger_category_filter.set(GilCategory::from_db_str(&val));
                            }
                        >
                            <option value="">{t!(i18n, gil_all_categories)}</option>
                            {GilCategory::ALL.iter().copied().map(|cat| {
                                view! {
                                    <option value=cat.as_str()>
                                        {move || category_label(i18n, cat)}
                                    </option>
                                }
                            }).collect_view()}
                        </select>
                        <input
                            type="search"
                            class="input text-sm py-1.5 px-3 w-56"
                            placeholder=move || t_string!(i18n, gil_search_items_placeholder)
                            prop:value=move || ledger_search.get()
                            on:input=move |ev| ledger_search.set(event_target_value(&ev))
                        />
                    </div>
                </div>

                {move || {
                    let cat_filter = ledger_category_filter.get();
                    let query = ledger_search.get().trim().to_lowercase();
                    let items_db = &tracked_data().items;
                    let filtered: Vec<GilLedgerEvent> = events.with_value(|list| {
                        list.iter()
                            .filter(|ev| cat_filter.is_none_or(|c| ev.category == c))
                            .filter(|ev| {
                                if query.is_empty() {
                                    return true;
                                }
                                let item_match = ev
                                    .item_id
                                    .and_then(|id| items_db.get(&ItemId(id)))
                                    .is_some_and(|item| item.name.to_lowercase().contains(&query));
                                let retainer_match = ev
                                    .retainer_name
                                    .as_deref()
                                    .is_some_and(|n| n.to_lowercase().contains(&query));
                                let char_match = ev.character_name.to_lowercase().contains(&query);
                                item_match || retainer_match || char_match
                            })
                            .cloned()
                            .collect()
                    });

                    if filtered.is_empty() {
                        view! {
                            <p class="text-sm text-[color:var(--color-text-muted)] py-6 text-center">
                                {t!(i18n, gil_no_transactions)}
                            </p>
                        }
                        .into_any()
                    } else {
                        view! {
                            <div class="overflow-x-auto">
                                <table class="w-full text-sm text-left">
                                    <thead class="text-xs uppercase text-[color:var(--color-text-muted)] border-b border-white/10">
                                        <tr>
                                            <th class="px-3 py-2">{t!(i18n, gil_col_time)}</th>
                                            <th class="px-3 py-2">{t!(i18n, gil_col_character)}</th>
                                            <th class="px-3 py-2">{t!(i18n, gil_col_category)}</th>
                                            <th class="px-3 py-2">{t!(i18n, gil_col_details)}</th>
                                            <th class="px-3 py-2 text-right">{t!(i18n, gil_col_change)}</th>
                                        </tr>
                                    </thead>
                                    <tbody class="divide-y divide-white/5">
                                        {filtered.into_iter().map(|ev| render_ledger_row(i18n, ev)).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        }
                        .into_any()
                    }
                }}

                {has_more_events.then(|| view! {
                    <div class="pt-2 flex justify-center">
                        <button
                            type="button"
                            class="btn-secondary text-sm"
                            on:click=move |_| event_limit.update(|n| *n = (*n + 50).min(200))
                        >
                            {t!(i18n, gil_load_more)}
                        </button>
                    </div>
                })}
            </section>

            // Privacy footer + Delete All danger zone
            <section class="panel p-5 rounded-xl flex flex-wrap items-center justify-between gap-4">
                <p class="text-xs text-[color:var(--color-text-muted)] max-w-prose">
                    {t!(i18n, gil_privacy_note)}
                </p>
                {move || if confirming_delete_all.get() {
                    view! {
                        <div class="flex flex-wrap items-center gap-2">
                            <span class="text-xs text-negative">{t!(i18n, gil_delete_all_confirm)}</span>
                            <button
                                type="button"
                                class="px-3 py-1.5 rounded-lg bg-red-800 hover:bg-red-700 text-white text-xs font-semibold"
                                disabled=move || delete_all_action.pending().get()
                                on:click=move |_| { delete_all_action.dispatch(viewer); }
                            >
                                {t!(i18n, gil_action_confirm_delete)}
                            </button>
                            <button
                                type="button"
                                class="btn-secondary text-xs py-1.5 px-3"
                                on:click=move |_| confirming_delete_all.set(false)
                            >
                                {t!(i18n, gil_action_cancel)}
                            </button>
                        </div>
                    }
                    .into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="px-3 py-1.5 rounded-lg bg-red-900/20 hover:bg-red-900/40 border border-red-800/40 text-negative text-xs font-semibold"
                            on:click=move |_| confirming_delete_all.set(true)
                        >
                            {t!(i18n, gil_delete_all_button)}
                        </button>
                    }
                    .into_any()
                }}
            </section>
        </div>
    }
}

fn render_character_row(
    i18n: I18nContext<Locale, I18nKeys>,
    viewer: u64,
    ch: GilCharacterSummary,
    expanded_chars: RwSignal<HashSet<String>>,
    confirming_delete_char: RwSignal<Option<String>>,
    consent_action: ConsentAction,
) -> impl IntoView {
    let char_id = ch.id.clone();
    let char_id_expand = ch.id.clone();
    let char_id_check = ch.id.clone();
    let char_id_del = ch.id.clone();
    let char_id_del_check = ch.id.clone();
    let char_id_num = ch.id.parse::<i64>().unwrap_or(0);
    let enabled = ch.gil_enabled;
    let retainers = ch.retainers.clone();
    let last_sync = ch
        .last_observed_at
        .map(|ts| ts.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "—".to_string());

    view! {
        <tr class="hover:bg-white/[0.02]">
            <td class="px-3 py-3 font-medium">
                <button
                    type="button"
                    class="inline-flex items-center gap-2 text-left hover:underline"
                    on:click=move |_| {
                        expanded_chars.update(|set| {
                            if !set.remove(&char_id_expand) {
                                set.insert(char_id_expand.clone());
                            }
                        });
                    }
                >
                    <span class="text-xs text-[color:var(--color-text-muted)]">
                        {move || if expanded_chars.with(|s| s.contains(&char_id_check)) { "▾" } else { "▸" }}
                    </span>
                    <span>{ch.name}</span>
                </button>
                {ch.claimed_character_id.is_some().then(|| view! {
                    <span class="ml-2 px-1.5 py-0.5 rounded text-[11px] bg-brand-800/40 text-brand-200 border border-brand-400/20">
                        {t!(i18n, gil_claimed_badge)}
                    </span>
                })}
                {(!enabled).then(|| view! {
                    <span class="ml-2 px-1.5 py-0.5 rounded text-[11px] bg-amber-900/40 text-amber-300 border border-amber-500/30">
                        {t!(i18n, gil_status_paused)}
                    </span>
                })}
            </td>
            <td class="px-3 py-3 text-[color:var(--color-text-muted)]">
                <WorldName id=AnySelector::World(ch.home_world) />
            </td>
            <td class="px-3 py-3 text-right tabular-nums">{format_gil_i64(ch.pocket_gil)}</td>
            <td class="px-3 py-3 text-right tabular-nums">{format_gil_i64(ch.retainer_gil)}</td>
            <td class="px-3 py-3 text-right font-semibold tabular-nums">{format_gil_i64(ch.total_gil)}</td>
            <td class=format!("px-3 py-3 text-right font-semibold tabular-nums {}", signed_gil_class(ch.period_net))>
                {format_signed_gil(ch.period_net)}
            </td>
            <td class="px-3 py-3 text-xs text-[color:var(--color-text-muted)] whitespace-nowrap">{last_sync}</td>
            <td class="px-3 py-3 text-right whitespace-nowrap">
                <div class="inline-flex items-center gap-2">
                    <button
                        type="button"
                        class="btn-secondary text-xs py-1 px-2.5"
                        disabled=move || consent_action.pending().get() || char_id_num <= 0
                        on:click=move |_| {
                            consent_action.dispatch((
                                viewer,
                                char_id_num,
                                GilConsentUpdate {
                                    enabled: !enabled,
                                    delete_history: false,
                                },
                            ));
                        }
                    >
                        {move || if enabled {
                            t_string!(i18n, gil_action_pause)
                        } else {
                            t_string!(i18n, gil_action_resume)
                        }}
                    </button>
                    {move || if confirming_delete_char.get().as_deref() == Some(char_id_del_check.as_str()) {
                        view! {
                            <button
                                type="button"
                                class="px-2.5 py-1 rounded-lg bg-red-800 hover:bg-red-700 text-white text-xs font-semibold"
                                disabled=move || consent_action.pending().get() || char_id_num <= 0
                                on:click=move |_| {
                                    consent_action.dispatch((
                                        viewer,
                                        char_id_num,
                                        GilConsentUpdate {
                                            enabled: false,
                                            delete_history: true,
                                        },
                                    ));
                                }
                            >
                                {t!(i18n, gil_action_confirm_delete)}
                            </button>
                            <button
                                type="button"
                                class="btn-secondary text-xs py-1 px-2"
                                on:click=move |_| confirming_delete_char.set(None)
                            >
                                {t!(i18n, gil_action_cancel)}
                            </button>
                        }
                        .into_any()
                    } else {
                        let cid_for_btn = char_id_del.clone();
                        view! {
                            <button
                                type="button"
                                class="px-2.5 py-1 rounded-lg bg-red-900/20 hover:bg-red-900/40 border border-red-800/30 text-negative text-xs"
                                on:click=move |_| confirming_delete_char.set(Some(cid_for_btn.clone()))
                            >
                                {t!(i18n, gil_action_delete_char)}
                            </button>
                        }
                        .into_any()
                    }}
                </div>
            </td>
        </tr>
        {move || expanded_chars.with(|s| s.contains(&char_id)).then(|| {
            let retainers = retainers.clone();
            view! {
                <tr class="bg-brand-950/20">
                    <td colspan="8" class="px-6 py-3">
                        {if retainers.is_empty() {
                            view! {
                                <span class="text-xs text-[color:var(--color-text-muted)]">
                                    {t!(i18n, gil_no_retainers_yet)}
                                </span>
                            }
                            .into_any()
                        } else {
                            view! {
                                <div class="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-2">
                                    {retainers.into_iter().map(|ret| {
                                        let obs = ret.observed_at.format("%m-%d %H:%M UTC").to_string();
                                        view! {
                                            <div class="flex items-center justify-between gap-2 px-3 py-2 rounded-lg bg-black/20 border border-white/5 text-xs">
                                                <div>
                                                    <div class="font-semibold">{ret.name}</div>
                                                    <div class="text-[11px] text-[color:var(--color-text-muted)]">{obs}</div>
                                                </div>
                                                <div class="flex items-center gap-1 font-semibold tabular-nums">
                                                    <GilIcon />
                                                    <span>{format_gil_i64(ret.gil)}</span>
                                                </div>
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            }
                            .into_any()
                        }}
                    </td>
                </tr>
            }
        })}
    }
}

fn render_ledger_row(i18n: I18nContext<Locale, I18nKeys>, ev: GilLedgerEvent) -> impl IntoView {
    let time_str = ev.observed_at.format("%Y-%m-%d %H:%M").to_string();
    let item_info = ev.item_id.and_then(|id| {
        tracked_data()
            .items
            .get(&ItemId(id))
            .map(|item| (id, item.name.as_str()))
    });
    let display_delta = if ev.category == GilCategory::RetainerTransfer && ev.net_delta == 0 {
        ev.pocket_delta
    } else {
        ev.net_delta
    };
    let delta_class = if ev.category.is_transfer() && ev.net_delta == 0 {
        "text-[color:var(--color-text-muted)]"
    } else {
        signed_gil_class(ev.net_delta)
    };
    let transfer_note =
        (ev.category == GilCategory::RetainerTransfer && ev.net_delta == 0).then(|| {
            if ev.pocket_delta > 0 {
                t_string!(
                    i18n,
                    gil_transfer_to_pocket,
                    amount = format_gil_i64(ev.pocket_delta)
                )
                .to_string()
            } else {
                t_string!(
                    i18n,
                    gil_transfer_to_retainer,
                    amount = format_gil_i64(ev.pocket_delta.abs())
                )
                .to_string()
            }
        });

    view! {
        <tr class="hover:bg-white/[0.02]">
            <td class="px-3 py-2.5 text-xs text-[color:var(--color-text-muted)] whitespace-nowrap tabular-nums">
                {time_str}
            </td>
            <td class="px-3 py-2.5 whitespace-nowrap">
                <span>{ev.character_name}</span>
            </td>
            <td class="px-3 py-2.5 whitespace-nowrap">
                <span class="px-2 py-0.5 rounded-full text-xs bg-brand-950/60 border border-white/10">
                    {move || category_label(i18n, ev.category)}
                </span>
            </td>
            <td class="px-3 py-2.5">
                <div class="flex flex-wrap items-center gap-2">
                    {item_info.map(|(item_id, name)| view! {
                        <AppLink
                            href=format!("/item/{item_id}")
                            attr:class="inline-flex items-center gap-1.5 hover:underline"
                        >
                            <ItemIcon icon_size=IconSize::Small item_id=item_id />
                            <span>{name}</span>
                        </AppLink>
                        {ev.hq.filter(|hq| *hq).map(|_| view! {
                            <span class="px-1 py-0.5 rounded text-[10px] font-bold bg-amber-500/20 text-amber-300">"HQ"</span>
                        })}
                        {ev.quantity.map(|qty| view! {
                            <span class="text-xs text-[color:var(--color-text-muted)] tabular-nums">"×"{qty}</span>
                        })}
                    })}
                    {ev.sale_source.map(|source| view! {
                        <span class="text-xs text-[color:var(--color-text-muted)]">
                            {move || match source {
                                GilSaleSource::History => t_string!(i18n, gil_sale_history),
                                GilSaleSource::Notification => t_string!(i18n, gil_sale_notification),
                                GilSaleSource::Inferred => t_string!(i18n, gil_sale_inferred),
                            }}
                        </span>
                    })}
                    {ev.sold_at.map(|at| view! {
                        <time class="text-xs text-[color:var(--color-text-muted)]" datetime=at.to_rfc3339()>
                            {t!(i18n, gil_sale_sold)}" "{at.format("%Y-%m-%d %H:%M UTC").to_string()}
                        </time>
                    })}
                    {(ev.category == GilCategory::RetainerSale && ev.item_id.is_none()).then(|| view! {
                        <span class="text-xs text-[color:var(--color-text-muted)]">{t!(i18n, gil_sale_unknown)}</span>
                    })}
                    {ev.retainer_name.map(|name| view! {
                        <span class="text-xs text-[color:var(--color-text-muted)]">{name}</span>
                    })}
                    {transfer_note.map(|note| view! {
                        <span class="text-xs text-[color:var(--color-text-muted)]">{note}</span>
                    })}
                </div>
            </td>
            <td class=format!("px-3 py-2.5 text-right font-semibold whitespace-nowrap tabular-nums {}", delta_class)>
                {if ev.category == GilCategory::RetainerTransfer && ev.net_delta == 0 {
                    format!("⇄ {}", format_gil_i64(display_delta.abs()))
                } else {
                    format_signed_gil(display_delta)
                }}
            </td>
        </tr>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ssr")]
    #[test]
    fn sale_rows_show_item_source_or_unidentified_remainder() {
        let _ = any_spawner::Executor::init_futures_executor();
        Owner::new().with(|| {
            let i18n = leptos_i18n::context::init_i18n_context::<Locale>();
            provide_context(i18n);
            let mut event = GilLedgerEvent {
                id: "1-1".into(),
                character_id: "1".into(),
                character_name: "Gil Main".into(),
                home_world: 63,
                observed_at: chrono::Utc::now(),
                category: GilCategory::RetainerSale,
                pocket_delta: 0,
                retainer_delta: 1900,
                net_delta: 1900,
                retainer_name: Some("Vault".into()),
                item_id: Some(5057),
                hq: Some(true),
                quantity: Some(10),
                sale_source: Some(GilSaleSource::Inferred),
                sold_at: None,
            };
            let row = render_ledger_row(i18n, event.clone()).to_html();
            for expected in [
                "/item/5057",
                "Vault",
                "Inferred from listings",
                "HQ",
                "×",
                "+1,900",
            ] {
                assert!(row.contains(expected), "missing {expected} in {row}");
            }
            event.item_id = None;
            event.sale_source = None;
            let row = render_ledger_row(i18n, event).to_html();
            assert!(row.contains("Unidentified retainer sales"));
            assert!(!row.contains("/item/"));
        });
    }

    #[test]
    fn signed_gil_formats_large_64_bit_totals() {
        assert_eq!(format_gil_i64(3_500_000_000), "3,500,000,000");
        assert_eq!(format_signed_gil(1_250_000), "+1,250,000");
        assert_eq!(format_signed_gil(-45_000), "-45,000");
        assert_eq!(format_signed_gil(0), "0");
    }
}
