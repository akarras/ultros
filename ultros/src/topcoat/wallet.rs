//! Private Gil History. Keep account permissions and series calculations
//! in the same database service as the hydrated profile page.
use super::*;
use ultros_api_types::gil::{GilCategory, GilDashboardResponse, GilSaleSource, GilTimeframe};
use ultros_app::i18n::{Locale, td_string};
use ultros_db::plugin::GilLedgerPage;

mod plots;
const LEDGER_PAGE: i64 = 40;

fn moment_in(
    locale: Locale,
    at: chrono::DateTime<chrono::Utc>,
) -> ::topcoat::view::Unescaped<String> {
    if locale == Locale::en {
        return moment(at);
    }
    let exact = at.format("%Y-%m-%d %H:%M UTC");
    let stamp = at.format("%Y-%m-%dT%H:%M:%SZ");
    let text = i18n::format_date_short(locale, at);
    ::topcoat::view::Unescaped::new_unchecked(format!(
        r#"<time datetime="{stamp}" title="{exact}">{text}</time>"#
    ))
}

fn category_name_in(locale: Locale, category: GilCategory) -> &'static str {
    use GilCategory::*;
    if locale == Locale::en {
        return match category {
            RetainerSale => "Retainer sale",
            MarketPurchase => "Market purchase",
            VendorBuy => "Vendor purchase",
            VendorSell => "Vendor sale",
            Teleport => "Teleport",
            Repair => "Repair",
            Meld => "Melding",
            QuestDuty => "Quest or duty",
            Trade => "Trade",
            Mail => "Mail",
            RetainerTransfer => "Retainer transfer",
            FcChest => "FC chest",
            Other => "Other",
        };
    }
    match category {
        RetainerSale => td_string!(locale, gil_cat_retainer_sale),
        MarketPurchase => td_string!(locale, gil_cat_market_purchase),
        VendorBuy => td_string!(locale, gil_cat_vendor_buy),
        VendorSell => td_string!(locale, gil_cat_vendor_sell),
        Teleport => td_string!(locale, gil_cat_teleport),
        Repair => td_string!(locale, gil_cat_repair),
        Meld => td_string!(locale, gil_cat_meld),
        QuestDuty => td_string!(locale, gil_cat_quest_duty),
        Trade => td_string!(locale, gil_cat_trade),
        Mail => td_string!(locale, gil_cat_mail),
        RetainerTransfer => td_string!(locale, gil_cat_retainer_transfer),
        FcChest => td_string!(locale, gil_cat_fc_chest),
        Other => td_string!(locale, gil_cat_other),
    }
}

fn sale_source_label(locale: Locale, source: GilSaleSource) -> &'static str {
    match source {
        GilSaleSource::History => td_string!(locale, gil_sale_history),
        GilSaleSource::Notification => td_string!(locale, gil_sale_notification),
        GilSaleSource::Inferred => td_string!(locale, gil_sale_inferred),
    }
}

fn timeframe_label(locale: Locale, window: GilTimeframe) -> &'static str {
    if locale == Locale::en {
        return if window == GilTimeframe::All {
            "All time"
        } else {
            window.as_str()
        };
    }
    match window {
        GilTimeframe::Day => td_string!(locale, gil_range_24h),
        GilTimeframe::Week => td_string!(locale, gil_range_7d),
        GilTimeframe::Month => td_string!(locale, gil_range_30d),
        GilTimeframe::Quarter => td_string!(locale, gil_range_90d),
        GilTimeframe::Year => td_string!(locale, gil_range_1y),
        GilTimeframe::All => td_string!(locale, gil_range_all),
    }
}

pub(super) fn money_style(value: i64) -> &'static str {
    match value.cmp(&0) {
        std::cmp::Ordering::Greater => "tc-gil tc-gain",
        std::cmp::Ordering::Less => "tc-gil tc-loss",
        _ => "tc-gil",
    }
}

#[allow(dead_code)]
pub(super) fn signed(value: i64) -> String {
    signed_in(Locale::en, value)
}

pub(super) fn signed_in(locale: Locale, value: i64) -> String {
    if value > 0 {
        format!("+{}", i18n::gil_in(locale, value))
    } else {
        i18n::gil_in(locale, value)
    }
}

fn ledger_link(q: &Query, changes: &[(&str, &str)]) -> String {
    format!("{}#tc-ledger", q.url(changes))
}

fn character_link(q: &Query, id: &str) -> String {
    let hide = if q.get("character_id") == id {
        q.get("hide")
    } else {
        ""
    };
    q.url(&[("character_id", id), ("page", ""), ("hide", hide)])
}

async fn heading(
    locale: Locale,
    q: &Query,
    title: &str,
    wallet: Option<&GilDashboardResponse>,
) -> Option<String> {
    let is_en = locale == Locale::en;
    let private_prefix = if is_en {
        "Only you can see this · "
    } else {
        ""
    };
    let profile_label = if is_en {
        "My profile"
    } else {
        td_string!(locale, profile)
    };
    let tabs_aria = if is_en {
        "Gil history"
    } else {
        td_string!(locale, gil_tracker_title)
    };
    let balances_tab = if is_en {
        "Balances"
    } else {
        td_string!(locale, gil_total_liquid)
    };
    let ledger_tab = if is_en {
        "Ledger"
    } else {
        td_string!(locale, gil_ledger_heading)
    };
    let chars_tab = if is_en {
        "Characters & uploads"
    } else {
        td_string!(locale, gil_characters_heading)
    };
    let blank_title = if is_en {
        "See where your gil goes"
    } else {
        td_string!(locale, gil_signin_title)
    };
    let blank_body = if is_en {
        "Balances and gil history for your characters and retainers, kept private to you."
    } else {
        td_string!(locale, gil_signin_body)
    };
    let sign_in_label = td_string!(locale, sign_in_discord);
    Some(markup! {
        <header class="tc-title">
            <div><h1>(title)</h1><span class="tc-dim">(private_prefix)<a href=(q.nav("/profile"))>(profile_label)</a></span></div>
            if wallet.is_some_and(|data| !data.characters.is_empty()) {
                <nav class="tc-tabs" aria-label=(tabs_aria)>
                    <a href="#tc-balances">(balances_tab)</a>
                    <a href="#tc-ledger">(ledger_tab)</a>
                    <a href="#tc-characters">(chars_tab)</a>
                </nav>
            }
        </header>
        if wallet.is_none() {
            (blank(
                "FaCoinsSolid",
                blank_title,
                blank_body,
                &q.login_to("/profile/gil"),
                sign_in_label,
            ))
        }
    })
}

pub(super) async fn dashboard(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let q = &site.query;
    if !q.supports(&[
        "range",
        "character_id",
        "include_transfers",
        "hide",
        "category",
        "q",
        "page",
    ]) || !matches!(q.get("include_transfers"), "" | "true" | "false")
        || q.get("q").len() > 320
    {
        return None;
    }
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = if is_en {
        "Gil history"
    } else {
        td_string!(locale, gil_tracker_title)
    };
    let description = if is_en {
        "Your private balances, income, spending and transaction history."
    } else {
        td_string!(locale, gil_tracker_summary)
    };
    let Some(user) = user else {
        return Some(site.page(
            title.into(),
            description.into(),
            heading(locale, q, title, None).await?,
        ));
    };
    let range = match q.get("range") {
        "" => GilTimeframe::Month,
        s => GilTimeframe::parse_str(s)?,
    };
    let owner = user.id as i64;
    let selected = match q.get("character_id") {
        "" => None,
        id => Some(id.parse::<i64>().ok().filter(|&n| n > 0)?),
    };
    let category = match q.get("category") {
        "" => None,
        cat => Some(GilCategory::from_db_str(cat)?),
    };
    let transfers = q.get("include_transfers") == "true";
    let search = q.get("q").trim().to_lowercase();
    // Vendor-only items have no market category, but can still be in the
    // ledger. Match localized and English item names and keep the game data on the server.
    let item_ids = if search.is_empty() {
        Vec::new()
    } else {
        let mut ids: Vec<i32> = site
            .data
            .items
            .iter()
            .filter(|(_, item)| item.name.to_lowercase().contains(&search))
            .map(|(id, _)| id.0)
            .collect();
        if !is_en {
            ids.extend(
                xiv_gen_db::data()
                    .items
                    .iter()
                    .filter(|(_, item)| item.name.to_lowercase().contains(&search))
                    .map(|(id, _)| id.0),
            );
            ids.sort_unstable();
            ids.dedup();
        }
        ids
    };
    let page = q.get("page").parse::<u32>().unwrap_or(1).max(1);
    let ledger = GilLedgerPage {
        limit: LEDGER_PAGE,
        offset: i64::from(page - 1) * LEDGER_PAGE,
        category,
        search,
        item_ids,
    };
    let data = site
        .state
        .db
        .user_gil_dashboard_filtered(owner, range, selected, transfers, ledger)
        .await
        .ok()?;
    let data = &data;
    let mut content = heading(locale, q, title, Some(data)).await?;
    if data.characters.is_empty() {
        let empty_title = if is_en {
            "Start recording gil"
        } else {
            td_string!(locale, gil_empty_title)
        };
        let empty_body = if is_en {
            "Connect the Ultros plug-in and turn on gil uploads for a character. Sales, purchases and everything else then appear here as you play."
        } else {
            td_string!(locale, gil_empty_body)
        };
        let empty_action = if is_en {
            "Connect the plug-in"
        } else {
            td_string!(locale, gil_profile_connect_plugin)
        };
        content.push_str(&markup! {
            <section id="tc-ledger">
                (blank(
                    "FaCoinsSolid",
                    empty_title,
                    empty_body,
                    "/plugin",
                    empty_action,
                ))
            </section>
        });
        return Some(site.page(title.into(), description.into(), content));
    }
    let char_id = selected.map(|id| id.to_string()).unwrap_or_default();
    let character = data.characters.iter().find(|c| c.id == char_id);
    let all_chars_label = td_string!(locale, gil_all_characters);
    let chosen = character
        .map(|c| format!("{} · {}", c.name, site.world(c.home_world)))
        .unwrap_or_else(|| {
            if selected.is_some() {
                if is_en {
                    "Unavailable character"
                } else {
                    td_string!(locale, unknown)
                }
            } else {
                all_chars_label
            }
            .into()
        });
    let chosen = chosen.as_str();
    let amount_visible = character.map_or(data.has_data, |c| c.last_observed_at.is_some());
    let transaction_net = data.period_earned.saturating_sub(data.period_spent);
    let summary_aria = if is_en {
        "Gil summary"
    } else {
        td_string!(locale, gil_total_liquid)
    };
    let timeframe_aria = if is_en {
        "Time range"
    } else {
        td_string!(locale, gil_timeframe_aria)
    };
    let char_label = td_string!(locale, gil_col_character);
    let include_transfers_label = if is_en {
        "Include transfers"
    } else {
        td_string!(locale, gil_show_transfers)
    };
    let update_label = if is_en {
        "Update"
    } else {
        td_string!(locale, gil_refresh)
    };
    let earned_label = if is_en {
        "Earned"
    } else {
        td_string!(locale, gil_gross_in_out)
    };
    let spent_label = if is_en {
        "Spent"
    } else {
        td_string!(locale, cost)
    };
    let change_label = if is_en {
        "Change"
    } else {
        td_string!(locale, gil_col_change)
    };
    let pocket_label = if is_en {
        "On hand"
    } else {
        td_string!(locale, gil_col_pocket)
    };
    let retainers_label = if is_en {
        "With retainers"
    } else {
        td_string!(locale, gil_col_retainers)
    };
    content.push_str(&markup!{
        <section id="tc-balances" aria-label=(summary_aria)>
            <div class="tc-title">
                <nav class="tc-tabs" aria-label=(timeframe_aria)>
                    for window in GilTimeframe::ALL {
                        <a aria-current=((*window==range).to_string()) href=(q.url(&[("range",window.as_str()),("page","")]))>
                            (timeframe_label(locale, *window))
                        </a>
                    }
                </nav>
                <form class="tc-controls" method="get">
                    <input type="hidden" name="range" value=(range.as_str())>
                    if !q.get("hide").is_empty() {
                        <input type="hidden" name="hide" value=(q.get("hide")) data-character-id=(&char_id)>
                    }
                    for key in ["q", "category", "lang"] {
                        if !q.get(key).is_empty() {<input type="hidden" name=(key) value=(q.get(key))>}
                    }
                    <label>(char_label)
                        <select name="character_id">
                            <option value="">(all_chars_label)</option>
                            for c in &data.characters {
                                if c.id==char_id {
                                    <option value=(&c.id) selected="selected">(&c.name)" · "(site.world(c.home_world))</option>
                                } else {
                                    <option value=(&c.id)>(&c.name)" · "(site.world(c.home_world))</option>
                                }
                            }
                        </select>
                    </label>
                    <label class="tc-toggle">
                        if transfers {
                            <input type="checkbox" name="include_transfers" value="true" checked="checked">
                        } else {
                            <input type="checkbox" name="include_transfers" value="true">
                        }
                        (include_transfers_label)
                    </label>
                    <button type="submit">(update_label)</button>
                </form>
            </div>
            if selected.is_some() && character.is_none() {
                <p class="tc-note">"That character isn’t available. "<a href=(q.url(&[("character_id",""),("page",""),("hide","")]))>(all_chars_label)</a></p>
            } else if !amount_visible {
                if is_en {
                    <p class="tc-note">"No balances recorded here yet. "<a href="/plugin">"Connect the Ultros plug-in"</a>" and enable gil uploads for a character to get started."</p>
                } else {
                    <p class="tc-note">(td_string!(locale, gil_empty_body))" "<a href="/plugin">(td_string!(locale, gil_profile_connect_plugin))</a></p>
                }
            } else {
                <div class="tc-verdict">
                    <p><strong class="tc-gil">(site.gil(data.total_gil))</strong>(trend(locale, data))</p>
                    <span class="tc-dim">(chosen)</span>
                </div>
                <dl class="tc-stats">
                    <div><dt>(earned_label)</dt><dd class="tc-gil">(site.gil(data.period_earned))</dd></div>
                    <div><dt>(spent_label)</dt><dd class="tc-gil">(site.gil(data.period_spent))</dd></div>
                    <div><dt>(change_label)</dt><dd class=(money_style(data.period_net))>(signed_in(locale, data.period_net))</dd></div>
                    <div><dt>(pocket_label)</dt><dd class="tc-gil">(site.gil(data.pocket_gil))</dd></div>
                    <div><dt>(retainers_label)</dt><dd class="tc-gil">(site.gil(data.retainer_gil))</dd></div>
                </dl>
                if transaction_net != data.period_net {
                    <p class="tc-chart-hint">"Earned minus spent is "<span class=(money_style(transaction_net))>(signed_in(locale, transaction_net))</span>". The rest of the change happened between uploads."</p>
                }
            }
        </section>
    });
    if amount_visible && (character.is_some() || selected.is_none()) {
        content.push_str(&plots::charts(q, data, locale).await?);
        content.push_str(&categories(q, data, locale).await?);
    }
    content.push_str(&transactions(site, data, page, category, chosen).await?);
    content.push_str(&characters(site, data).await?);
    Some(site.page(title.into(), description.into(), content))
}

/// What the balance did over the chosen period, in a sentence.
fn trend(locale: Locale, data: &GilDashboardResponse) -> String {
    if locale != Locale::en {
        let range = timeframe_label(locale, data.range);
        let net = signed_in(locale, data.period_net);
        let mut text = format!(
            " · {}: {net}",
            td_string!(locale, gil_net_period, range = range)
        );
        if data.daily_avg_net != 0 && data.daily_avg_net != data.period_net {
            text.push_str(&format!(
                " · {}: {}",
                td_string!(locale, gil_daily_avg),
                signed_in(locale, data.daily_avg_net)
            ));
        }
        return text;
    }
    let period = match data.range {
        GilTimeframe::Day => "over the last day",
        GilTimeframe::Week => "over 7 days",
        GilTimeframe::Month => "over 30 days",
        GilTimeframe::Quarter => "over 90 days",
        GilTimeframe::Year => "over a year",
        GilTimeframe::All => "since recording began",
    };
    let amount = i18n::gil_in(locale, data.period_net.unsigned_abs());
    match data.period_net.signum() {
        0 => format!("No change {period}."),
        sign => {
            let way = if sign > 0 { "Up" } else { "Down" };
            let mut text = format!("{way} {amount} {period}");
            if data.daily_avg_net != 0 && data.daily_avg_net != data.period_net {
                text.push_str(&format!(
                    ", about {} a day",
                    i18n::gil_in(locale, data.daily_avg_net.unsigned_abs())
                ));
            }
            text.push('.');
            text
        }
    }
}

/// "Today", "Yesterday", then the date. Days are UTC, like the daily totals.
#[allow(dead_code)]
fn day_name(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    day_name_in(Locale::en, day, today)
}

fn day_name_in(locale: Locale, day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    let diff = (today - day).num_days();
    if locale == Locale::en {
        return match diff {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            2..=300 => day.format("%A, %b %-d").to_string(),
            _ => day.format("%b %-d, %Y").to_string(),
        };
    }
    match diff {
        0 => match locale {
            Locale::ja => "今日",
            Locale::de => "Heute",
            Locale::fr => "Aujourd’hui",
            Locale::ko => "오늘",
            Locale::cn | Locale::tc => "今天",
            Locale::en => "Today",
        }
        .into(),
        1 => match locale {
            Locale::ja => "昨日",
            Locale::de => "Gestern",
            Locale::fr => "Hier",
            Locale::ko => "어제",
            Locale::cn | Locale::tc => "昨天",
            Locale::en => "Yesterday",
        }
        .into(),
        _ => i18n::format_date_day(locale, day),
    }
}

async fn categories(q: &Query, data: &GilDashboardResponse, locale: Locale) -> Option<String> {
    if data.categories.is_empty() {
        return Some(String::new());
    }
    let is_en = locale == Locale::en;
    let peak = data
        .categories
        .iter()
        .map(|row| row.earned.max(row.spent))
        .max()
        .unwrap_or(1)
        .max(1);
    let section_heading = if is_en {
        "Income & spending"
    } else {
        td_string!(locale, gil_category_breakdown_title)
    };
    let table_aria = if is_en {
        "Gil by category"
    } else {
        td_string!(locale, gil_category_breakdown_title)
    };
    let col_category = td_string!(locale, gil_col_category);
    let col_events = if is_en {
        "Events"
    } else {
        td_string!(locale, add_recipe_count_label)
    };
    let col_earned = if is_en {
        "Earned"
    } else {
        td_string!(locale, gil_gross_in_out)
    };
    let col_spent = if is_en {
        "Spent"
    } else {
        td_string!(locale, cost)
    };
    let col_net = if is_en {
        "Net"
    } else {
        td_string!(locale, gil_col_period_net)
    };
    Some(markup! {
        <section class="tc-wallet-block" id="tc-categories">
            <div class="tc-title"><h2>(section_heading)</h2>if is_en {<span class="tc-dim">"Pick one to see its transactions"</span>}</div>
            <div class="tc-scroll">
                <table class="tc-compact" aria-label=(table_aria)>
                    <thead><tr><th>(col_category)</th><th>(col_events)</th><th>(col_earned)</th><th>(col_spent)</th><th>(col_net)</th></tr></thead>
                    <tbody>
                        for c in &data.categories {
                            <tr class=(if q.get("category")==c.category.as_str() {"tc-selected"}else{""})>
                                <th scope="row"><a href=(ledger_link(q,&[("category",c.category.as_str()),("q",""),("page","")]))>(category_name_in(locale, c.category))</a></th>
                                <td data-column="Events">(i18n::gil_in(locale, c.count))</td>
                                <td data-column="Earned">
                                    <meter min="0" max=(peak) value=(c.earned) aria-label=(format!("{} {col_earned}",category_name_in(locale, c.category)))></meter>
                                    <span class="tc-gil">(i18n::gil_in(locale, c.earned))</span>
                                </td>
                                <td data-column="Spent">
                                    <meter min="0" max=(peak) value=(c.spent) aria-label=(format!("{} {col_spent}",category_name_in(locale, c.category)))></meter>
                                    <span class="tc-gil">(i18n::gil_in(locale, c.spent))</span>
                                </td>
                                <td data-column="Net"><span class=(money_style(c.net))>(signed_in(locale, c.net))</span></td>
                            </tr>
                        }
                    </tbody>
                </table>
            </div>
        </section>
    })
}

async fn transactions(
    site: &Site<'_>,
    data: &GilDashboardResponse,
    page: u32,
    category: Option<GilCategory>,
    chosen: &str,
) -> Option<String> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    let filtered = category.is_some() || !q.get("q").trim().is_empty();
    let today = chrono::Utc::now().date_naive();
    let days = data
        .events
        .chunk_by(|a, b| a.observed_at.date_naive() == b.observed_at.date_naive())
        .map(|events| {
            let day = events[0].observed_at.date_naive();
            // A filtered page doesn't add up to the day, so don't imply it does.
            let net = (!filtered)
                .then(|| {
                    let key = day.to_string();
                    data.daily_net.iter().find(|row| row.day == key)
                })
                .flatten()
                .map(|row| row.net);
            (day_name_in(locale, day, today), net, events)
        })
        .collect::<Vec<_>>();
    // One character's ledger needn't repeat the name on every row.
    let named = data.characters.len() > 1 && q.get("character_id").is_empty();
    let span = if named { "3" } else { "2" };
    let ledger_heading = if is_en {
        "Ledger"
    } else {
        td_string!(locale, gil_ledger_heading)
    };
    let search_label = if is_en {
        "Item, retainer or character"
    } else {
        td_string!(locale, search)
    };
    let search_placeholder = if is_en {
        "Search transactions"
    } else {
        td_string!(locale, gil_search_items_placeholder)
    };
    let category_label = td_string!(locale, gil_col_category);
    let all_categories_label = td_string!(locale, gil_all_categories);
    let search_btn = td_string!(locale, search);
    let clear_label = if is_en {
        "Clear"
    } else {
        td_string!(locale, clear_all)
    };
    let view_listings_label = if is_en {
        "View active listings"
    } else {
        td_string!(locale, retainers_all_listings_title)
    };
    let no_tx_msg = if is_en {
        "No transactions found. Try a longer period or include transfers."
    } else {
        td_string!(locale, gil_no_transactions)
    };
    let table_aria = if is_en {
        "Gil transactions"
    } else {
        td_string!(locale, gil_ledger_heading)
    };
    let col_activity = if is_en {
        "Activity"
    } else {
        td_string!(locale, gil_col_details)
    };
    let col_character = td_string!(locale, gil_col_character);
    let col_time = if is_en {
        "Time · UTC".to_owned()
    } else {
        format!("{} · UTC", td_string!(locale, gil_col_time))
    };
    let col_gil = if is_en {
        "Gil"
    } else {
        td_string!(locale, gil_col_change)
    };
    let hq_badge = site.quality(true);
    let pocket_short = if is_en {
        "On hand"
    } else {
        td_string!(locale, gil_col_pocket)
    };
    let retainers_short = td_string!(locale, gil_col_retainers);
    let older_link = if is_en {
        "Older →".to_owned()
    } else {
        format!("{} →", td_string!(locale, gil_load_more))
    };
    Some(markup! {
        <section id="tc-ledger" class="tc-wallet-block">
            <div class="tc-title">
                <div>
                    <h2>(ledger_heading)</h2>
                    <a class="tc-ledger-scope" href="#tc-balances">(chosen)" · "(timeframe_label(locale, data.range))</a>
                </div>
                <form class="tc-controls" method="get" action="#tc-ledger">
                    for k in ["range","character_id","include_transfers","hide","lang"] {
                        if !q.get(k).is_empty() {<input type="hidden" name=(k) value=(q.get(k))>}
                    }
                    <label>(search_label)
                        <input type="search" name="q" value=(q.get("q")) maxlength="120" placeholder=(search_placeholder)>
                    </label>
                    <label>(category_label)
                        <select name="category">
                            <option value="">(all_categories_label)</option>
                            for &kind in GilCategory::ALL {
                                if category==Some(kind) {
                                    <option value=(kind.as_str()) selected="selected">(category_name_in(locale, kind))</option>
                                } else if !kind.is_transfer() || q.get("include_transfers")=="true" {
                                    <option value=(kind.as_str())>(category_name_in(locale, kind))</option>
                                }
                            }
                        </select>
                    </label>
                    <button type="submit">(search_btn)</button>
                    if filtered {
                        <a href=(ledger_link(q,&[("q",""),("category",""),("page","")]))>(clear_label)</a>
                    }
                </form>
            </div>
            if filtered {
                <p class="tc-dim">
                    if is_en { "These filters apply to transactions only. The charts show the full period." }
                    if category==Some(GilCategory::RetainerSale) { " "<a href=(q.nav("/retainers/listings"))>(view_listings_label)</a> }
                </p>
            }
            if category.is_some_and(|c|c.is_transfer()) && q.get("include_transfers")!="true" {
                <p class="tc-note">"Transfers are hidden. "<a href=(ledger_link(q,&[("include_transfers","true"),("page","")]))>(td_string!(locale, gil_show_transfers))</a></p>
            } else if data.events.is_empty() && page>1 {
                <p class="tc-note">(no_tx_msg)" "<a href=(ledger_link(q,&[("page","")]))>(if is_en { "Show newest" } else { td_string!(locale, gil_refresh) })</a></p>
            } else if data.events.is_empty() {
                <p class="tc-note">(no_tx_msg)</p>
            } else {
                <div class="tc-scroll">
                    <table class="tc-compact" aria-label=(table_aria)>
                        <thead><tr><th>(col_activity)</th>if named {<th>(col_character)</th>}<th>(&col_time)</th><th>(col_gil)</th></tr></thead>
                        for (day,net,events) in days {
                            <tbody>
                                <tr class="tc-day-row"><th colspan=(span) scope="rowgroup">(day)</th>
                                    <td>if let Some(net)=net {<span class=(money_style(net))>(signed_in(locale, net))</span>}</td></tr>
                                for event in events {
                                    <tr data-category=(event.category.as_str())>
                                        <th scope="row">
                                            if let Some(item) = event.item_id {
                                                <a href=(q.nav(format!("/item/{}/{}",site.world(event.home_world),item)))>
                                                    <img loading="lazy" width="32" height="32" alt="" src=(icon(item))>
                                                    <span>(site.item_name(item))
                                                        if event.hq==Some(true) {" "(hq_badge)}
                                                        if let Some(n)=event.quantity {" × "(site.gil(n))}
                                                        <small>
                                                            (category_name_in(locale, event.category))
                                                            if let Some(seller)=&event.retainer_name {" · "(seller)}
                                                            if let Some(source)=event.sale_source {" · "(sale_source_label(locale, source))}
                                                        </small>
                                                        if let Some(at)=event.sold_at {
                                                            <small>(td_string!(locale, gil_sale_sold))" "(at.format("%Y-%m-%d %H:%M UTC").to_string())</small>
                                                        }
                                                    </span>
                                                </a>
                                            } else {
                                                <span class="tc-ledger-plain">
                                                    if event.category == GilCategory::RetainerSale {
                                                        (td_string!(locale, gil_sale_unknown))
                                                    } else { (category_name_in(locale, event.category)) }
                                                    if let Some(seller)=&event.retainer_name {<small>(seller)</small>}
                                                </span>
                                            }
                                        </th>
                                        if named {<td data-column="Character">(&event.character_name)<small>(site.world(event.home_world))</small></td>}
                                        <td data-column="Time"><time datetime=(event.observed_at.to_rfc3339())>(event.observed_at.format("%H:%M").to_string())</time></td>
                                        <td data-column="Gil"><span class=(money_style(event.net_delta))>(signed_in(locale, event.net_delta))</span>
                                            // Moving gil nets to nothing. Say where it went.
                                            if event.pocket_delta!=0 && event.retainer_delta!=0 {
                                                <small>(pocket_short)" "(signed_in(locale, event.pocket_delta))" · "(retainers_short)" "(signed_in(locale, event.retainer_delta))</small>
                                            }
                                        </td>
                                    </tr>
                                }
                            </tbody>
                        }
                    </table>
                </div>
            }
            if page>1 || data.has_more_events {
                <nav class="tc-pager" aria-label="Transaction pages">
                    if page>1 { <a rel="prev" href=(ledger_link(q,&[("page",&(page-1).to_string())]))>"← Newer"</a> }
                    <span>if is_en { "Page " }(site.gil(page))</span>
                    if data.has_more_events { <a rel="next" href=(ledger_link(q,&[("page",&page.saturating_add(1).to_string())]))>(&older_link)</a> }
                </nav>
            }
        </section>
    })
}

// The full profile confirms a single deletion inline in the character row.
// The dialog also needs to explain what is deleted and what happens to uploads.
fn deletion_messages(locale: Locale) -> (String, String) {
    let (character, warning) = match locale {
        Locale::en => (
            "Delete this character’s gil balances and transactions?",
            "Gil uploads will be paused. This cannot be undone.",
        ),
        Locale::ja => (
            "このキャラクターのギル残高と取引履歴を削除しますか？",
            "ギルのアップロードも一時停止されます。削除したデータは元に戻せません。",
        ),
        Locale::de => (
            "Gil-Kontostände und Transaktionen dieses Charakters löschen?",
            "Gil-Uploads werden pausiert. Das Löschen kann nicht rückgängig gemacht werden.",
        ),
        Locale::fr => (
            "Supprimer les soldes de gils et les transactions de ce personnage ?",
            "La synchronisation des gils sera suspendue. La suppression est irréversible.",
        ),
        Locale::ko => (
            "이 캐릭터의 길 잔액과 거래 내역을 삭제하시겠습니까?",
            "길 업로드가 일시 중지됩니다. 삭제한 데이터는 복구할 수 없습니다.",
        ),
        Locale::cn => (
            "确定要删除此角色的金币余额和交易明细吗？",
            "金币上传将暂停。已删除的数据无法恢复。",
        ),
        Locale::tc => (
            "確定要刪除此角色的金幣餘額與交易明細嗎？",
            "金幣上傳將暫停。已刪除的資料無法復原。",
        ),
    };
    let all = td_string!(locale, gil_delete_all_confirm);
    (format!("{character} {warning}"), format!("{all} {warning}"))
}

async fn characters(site: &Site<'_>, data: &GilDashboardResponse) -> Option<String> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let q = &site.query;
    let heading = if is_en {
        "Characters & uploads"
    } else {
        td_string!(locale, gil_characters_heading)
    };
    let connect_device = if is_en {
        "Connect a device"
    } else {
        td_string!(locale, plugin_devices_connect_button)
    };
    let col_char = td_string!(locale, gil_col_character);
    let col_pocket = td_string!(locale, gil_col_pocket);
    let col_retainers = td_string!(locale, gil_col_retainers);
    let col_balance = if is_en {
        "Balance"
    } else {
        td_string!(locale, gil_col_total)
    };
    let col_earned = if is_en {
        "Earned"
    } else {
        td_string!(locale, gil_gross_in_out)
    };
    let col_spent = if is_en {
        "Spent"
    } else {
        td_string!(locale, cost)
    };
    let col_net = if is_en {
        "Net"
    } else {
        td_string!(locale, gil_col_period_net)
    };
    let col_uploads = if is_en {
        "Uploads"
    } else {
        td_string!(locale, gil_col_actions)
    };
    let verified_badge = if is_en {
        "Verified"
    } else {
        td_string!(locale, gil_claimed_badge)
    };
    let status_on = if is_en {
        "On"
    } else {
        td_string!(locale, gil_status_active)
    };
    let status_paused = td_string!(locale, gil_status_paused);
    let pause_btn = td_string!(locale, gil_action_pause);
    let resume_btn = td_string!(locale, gil_action_resume);
    let delete_char_btn = td_string!(locale, gil_action_delete_char);
    let delete_all_btn = td_string!(locale, gil_delete_all_button);
    let (delete_character, delete_all) = deletion_messages(locale);
    let dialog_title = if is_en {
        "Gil history"
    } else {
        td_string!(locale, gil_tracker_title)
    };
    let cancel_btn = td_string!(locale, gil_action_cancel);
    let confirm_btn = td_string!(locale, gil_action_confirm_delete);
    let updated_prefix = if is_en {
        "Updated "
    } else {
        td_string!(locale, gil_col_last_sync)
    };
    Some(markup! {
        <section id="tc-characters" class="tc-wallet-block">
            <div class="tc-title">
                <h2>(heading)</h2>
                <a href="/plugin">(connect_device)</a>
            </div>
            if !data.characters.is_empty() {
                <p class="tc-chart-hint">(if is_en { "Pausing uploads keeps your existing history. Deleting history also pauses uploads." } else { td_string!(locale, gil_privacy_note) })</p>
                <div class="tc-scroll">
                    <table class="tc-compact" aria-label=(heading)>
                        <thead><tr><th>(col_char)</th><th>(col_pocket)</th><th>(col_retainers)</th><th>(col_balance)</th><th>(col_earned)</th><th>(col_spent)</th><th>(col_net)</th><th>(col_uploads)</th></tr></thead>
                        <tbody>
                            for c in &data.characters {
                                <tr data-character=(&c.id)>
                                    <th scope="row">
                                        <a href=(character_link(q, &c.id))>(&c.name)" · "(site.world(c.home_world))</a>
                                        if c.claimed_character_id.is_some() {<small>(verified_badge)</small>}
                                        if let Some(last)=c.last_observed_at {<small>(updated_prefix)(if is_en { "" } else { " " })(moment_in(locale, last))</small>}
                                        else {<small>(if is_en { "No uploads yet" } else { td_string!(locale, gil_no_retainers_yet) })</small>}
                                        if !c.retainers.is_empty() {
                                            <details>
                                                <summary>(col_retainers)" ("(c.retainers.len())")"</summary>
                                                <ul>for seller in &c.retainers {
                                                    <li>(&seller.name)" · "<span class="tc-gil">(site.gil(seller.gil))</span>
                                                    <small>(moment_in(locale, seller.observed_at))</small></li>
                                                }</ul>
                                            </details>
                                        }
                                    </th>
                                    <td data-column="Pocket"><span class="tc-gil">(site.gil(c.pocket_gil))</span></td>
                                    <td data-column="Retainers"><span class="tc-gil">(site.gil(c.retainer_gil))</span></td>
                                    <td data-column="Balance"><span class="tc-gil tc-price">(site.gil(c.total_gil))</span></td>
                                    <td data-column="Earned"><span class="tc-gil">(site.gil(c.period_earned))</span></td>
                                    <td data-column="Spent"><span class="tc-gil">(site.gil(c.period_spent))</span></td>
                                    <td data-column="Net"><span class=(money_style(c.period_net))>(signed_in(locale, c.period_net))</span></td>
                                    <td data-column="Uploads">
                                        <span class=(if c.gil_enabled{"tc-gain"}else{"tc-dim"})>(if c.gil_enabled{status_on}else{status_paused})</span>
                                        <button type="button" class="tc-view-button" data-consent=(if c.gil_enabled{"pause"}else{"resume"}) hidden="hidden">
                                            (if c.gil_enabled{pause_btn}else{resume_btn})
                                        </button>
                                        <button type="button" class="tc-view-button" data-consent="delete" hidden="hidden">(delete_char_btn)</button>
                                    </td>
                                </tr>
                            }
                        </tbody>
                    </table>
                </div>
                <p class="tc-note" id="tc-consent-fallback"><a href=(q.nav("?full=1"))>(if is_en { "Open upload controls and data deletion" } else { delete_all_btn })</a></p>
                <button type="button" class="tc-view-button" data-consent="all" hidden="hidden">(delete_all_btn)</button>
                <dialog id="tc-consent" class="tc-consent-dialog" aria-labelledby="tc-consent-title" aria-describedby="tc-consent-info">
                    <h2 id="tc-consent-title">(dialog_title)</h2>
                    <p id="tc-consent-info" data-delete=(&delete_character) data-all=(&delete_all)></p>
                    <output role="status" aria-live="polite"></output>
                    <div class="tc-controls">
                        <button type="button" value="cancel" autofocus="autofocus">(cancel_btn)</button>
                        <button type="button" value="confirm">(confirm_btn)</button>
                    </div>
                </dialog>
            } else {
                <p class="tc-note">(if is_en { "Connect a character to see its balance here." } else { td_string!(locale, gil_empty_body) })</p>
            }
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_links_only_reset_hidden_series_when_switching_characters() {
        let q = Query::parse(
            &"/profile/gil?character_id=42&hide=total%2C7&page=2&range=7d"
                .parse()
                .unwrap(),
        );
        let follow = |id| {
            let url = format!("/profile/gil{}", character_link(&q, id));
            Query::parse(&url.parse().unwrap())
        };
        let same = follow("42");
        assert_eq!(same.get("hide"), "total,7");
        assert_eq!(same.get("page"), "");
        let other = follow("7");
        assert_eq!(other.get("hide"), "");
        assert_eq!(other.get("range"), "7d");
        assert_eq!(other.get("character_id"), "7");
    }

    #[test]
    fn deletion_prompts_distinguish_one_character_from_the_account_in_every_locale() {
        let (english_character, english_all) = deletion_messages(Locale::en);
        for locale in i18n::ALL_LOCALES {
            let (character, all) = deletion_messages(locale);
            let question = td_string!(locale, gil_delete_all_confirm);
            assert!(!character.contains(question));
            let warning = all.strip_prefix(question).unwrap();
            assert!(!warning.trim().is_empty());
            assert!(character.ends_with(warning));
            if locale != Locale::en {
                assert_ne!(character, english_character);
                assert_ne!(all, english_all);
            }
        }
    }

    #[test]
    fn sale_sources_distinguish_receipts_from_estimates() {
        assert_eq!(
            sale_source_label(Locale::en, GilSaleSource::Inferred),
            "Inferred from listings"
        );
        assert_eq!(
            sale_source_label(Locale::en, GilSaleSource::Notification),
            "Sale notification"
        );
        assert_eq!(
            sale_source_label(Locale::ja, GilSaleSource::History),
            "販売履歴"
        );
    }

    #[test]
    fn days_are_named_the_way_people_say_them() {
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!(day_name(day(22), day(22)), "Today");
        assert_eq!(day_name(day(21), day(22)), "Yesterday");
        assert_eq!(day_name(day(19), day(22)), "Saturday, Dec 19");
        let old = chrono::NaiveDate::from_ymd_opt(2025, 11, 3).unwrap();
        assert_eq!(day_name(old, day(22)), "Nov 3, 2025");
    }

    #[test]
    fn day_name_localizes_japanese() {
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!(day_name_in(Locale::ja, day(22), day(22)), "今日");
        assert_eq!(day_name_in(Locale::ja, day(21), day(22)), "昨日");
        assert_eq!(day_name_in(Locale::ja, day(19), day(22)), "2026/12/19");
        let old = chrono::NaiveDate::from_ymd_opt(2025, 11, 3).unwrap();
        assert_eq!(day_name_in(Locale::ja, old, day(22)), "2025/11/3");
    }
}
