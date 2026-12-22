//! Private Gil History. Keep account permissions and series calculations
//! in the same database service as the hydrated profile page.
use super::*;
use ultros_api_types::gil::{GilCategory, GilDashboardResponse, GilTimeframe};
use ultros_db::plugin::GilLedgerPage;

mod plots;
const LEDGER_PAGE: i64 = 40;

fn category_name(category: GilCategory) -> &'static str {
    use GilCategory::*;
    match category {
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
    }
}

pub(super) fn money_style(value: i64) -> &'static str {
    match value.cmp(&0) {
        std::cmp::Ordering::Greater => "tc-gil tc-gain",
        std::cmp::Ordering::Less => "tc-gil tc-loss",
        _ => "tc-gil",
    }
}

pub(super) fn signed(value: i64) -> String {
    if value > 0 {
        format!("+{}", gil(value))
    } else {
        gil(value)
    }
}

fn ledger_link(q: &Query, changes: &[(&str, &str)]) -> String {
    format!("{}#tc-ledger", q.url(changes))
}

async fn heading(title: &str, wallet: Option<&GilDashboardResponse>) -> Option<String> {
    Some(markup! {
        <header class="tc-title">
            <div><h1>(title)</h1><span class="tc-dim">"Only you can see this · "<a href="/profile">"My profile"</a></span></div>
            if wallet.is_some_and(|data| !data.characters.is_empty()) {
                <nav class="tc-tabs" aria-label="Gil history">
                    <a href="#tc-balances">"Balances"</a>
                    <a href="#tc-ledger">"Ledger"</a>
                    <a href="#tc-characters">"Characters & uploads"</a>
                </nav>
            }
        </header>
        if wallet.is_none() {
            (blank(
                "FaCoinsSolid",
                "See where your gil goes",
                "Balances and gil history for your characters and retainers, kept private to you.",
                "/login?next=/profile/gil",
                "Sign in with Discord",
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
    let title = "Gil history";
    let description = "Your private balances, income, spending and transaction history.";
    let Some(user) = user else {
        return Some(site.page(
            title.into(),
            description.into(),
            heading(title, None).await?,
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
    // ledger. Match every item and keep the game data on the server.
    let item_ids = if search.is_empty() {
        Vec::new()
    } else {
        xiv_gen_db::data()
            .items
            .iter()
            .filter(|(_, item)| item.name.to_lowercase().contains(&search))
            .map(|(id, _)| id.0)
            .collect()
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
    let mut content = heading(title, Some(data)).await?;
    if data.characters.is_empty() {
        content.push_str(&markup! {
            <section id="tc-ledger">
                (blank(
                    "FaCoinsSolid",
                    "Start recording gil",
                    "Connect the Ultros plug-in and turn on gil uploads for a character. Sales, purchases and everything else then appear here as you play.",
                    "/plugin",
                    "Connect the plug-in",
                ))
            </section>
        });
        return Some(site.page(title.into(), description.into(), content));
    }
    let char_id = selected.map(|id| id.to_string()).unwrap_or_default();
    let character = data.characters.iter().find(|c| c.id == char_id);
    let chosen = character
        .map(|c| format!("{} · {}", c.name, site.world(c.home_world)))
        .unwrap_or_else(|| {
            if selected.is_some() {
                "Unavailable character"
            } else {
                "All characters"
            }
            .into()
        });
    let chosen = chosen.as_str();
    let amount_visible = character.map_or(data.has_data, |c| c.last_observed_at.is_some());
    let transaction_net = data.period_earned.saturating_sub(data.period_spent);
    content.push_str(&markup!{
        <section id="tc-balances" aria-label="Gil summary">
            <div class="tc-title">
                <nav class="tc-tabs" aria-label="Time range">
                    for window in GilTimeframe::ALL {
                        <a aria-current=((*window==range).to_string()) href=(q.url(&[("range",window.as_str()),("page","")]))>
                            (if *window==GilTimeframe::All {"All time"}else{window.as_str()})
                        </a>
                    }
                </nav>
                <form class="tc-controls" method="get">
                    <input type="hidden" name="range" value=(range.as_str())>
                    for key in ["q", "category"] {
                        if !q.get(key).is_empty() {<input type="hidden" name=(key) value=(q.get(key))>}
                    }
                    <label>"Character"
                        <select name="character_id">
                            <option value="">"All characters"</option>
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
                        "Include transfers"
                    </label>
                    <button type="submit">"Update"</button>
                </form>
            </div>
            if selected.is_some() && character.is_none() {
                <p class="tc-note">"That character isn’t available. "<a href=(q.url(&[("character_id",""),("page",""),("hide","")]))>"Show my characters"</a></p>
            } else if !amount_visible {
                <p class="tc-note">"No balances recorded here yet. "<a href="/plugin">"Connect the Ultros plug-in"</a>" and enable gil uploads for a character to get started."</p>
            } else {
                <div class="tc-verdict">
                    <p><strong class="tc-gil">(gil(data.total_gil))</strong>(trend(data))</p>
                    <span class="tc-dim">(chosen)</span>
                </div>
                <dl class="tc-stats">
                    <div><dt>"Earned"</dt><dd class="tc-gil">(gil(data.period_earned))</dd></div>
                    <div><dt>"Spent"</dt><dd class="tc-gil">(gil(data.period_spent))</dd></div>
                    <div><dt>"Change"</dt><dd class=(money_style(data.period_net))>(signed(data.period_net))</dd></div>
                    <div><dt>"On hand"</dt><dd class="tc-gil">(gil(data.pocket_gil))</dd></div>
                    <div><dt>"With retainers"</dt><dd class="tc-gil">(gil(data.retainer_gil))</dd></div>
                </dl>
                if transaction_net != data.period_net {
                    <p class="tc-chart-hint">"Earned minus spent is "<span class=(money_style(transaction_net))>(signed(transaction_net))</span>". The rest of the change happened between uploads."</p>
                }
            }
        </section>
    });
    if amount_visible && (character.is_some() || selected.is_none()) {
        content.push_str(&plots::charts(q, data).await?);
        content.push_str(&categories(q, data).await?);
    }
    content.push_str(&transactions(site, data, page, category, chosen).await?);
    content.push_str(&characters(site, data).await?);
    Some(site.page(title.into(), description.into(), content))
}

/// What the balance did over the chosen period, in a sentence.
fn trend(data: &GilDashboardResponse) -> String {
    let period = match data.range {
        GilTimeframe::Day => "over the last day",
        GilTimeframe::Week => "over 7 days",
        GilTimeframe::Month => "over 30 days",
        GilTimeframe::Quarter => "over 90 days",
        GilTimeframe::Year => "over a year",
        GilTimeframe::All => "since recording began",
    };
    let amount = gil(data.period_net.unsigned_abs());
    match data.period_net.signum() {
        0 => format!("No change {period}."),
        sign => {
            let way = if sign > 0 { "Up" } else { "Down" };
            let mut text = format!("{way} {amount} {period}");
            if data.daily_avg_net != 0 && data.daily_avg_net != data.period_net {
                text.push_str(&format!(
                    ", about {} a day",
                    gil(data.daily_avg_net.unsigned_abs())
                ));
            }
            text.push('.');
            text
        }
    }
}

/// "Today", "Yesterday", then the date. Days are UTC, like the daily totals.
fn day_name(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=300 => day.format("%A, %b %-d").to_string(),
        _ => day.format("%b %-d, %Y").to_string(),
    }
}

async fn categories(q: &Query, data: &GilDashboardResponse) -> Option<String> {
    if data.categories.is_empty() {
        return Some(String::new());
    }
    let peak = data
        .categories
        .iter()
        .map(|row| row.earned.max(row.spent))
        .max()
        .unwrap_or(1)
        .max(1);
    Some(markup! {
        <section class="tc-wallet-block" id="tc-categories">
            <div class="tc-title"><h2>"Income & spending"</h2><span class="tc-dim">"Pick one to see its transactions"</span></div>
            <div class="tc-scroll">
                <table class="tc-compact" aria-label="Gil by category">
                    <thead><tr><th>"Category"</th><th>"Events"</th><th>"Earned"</th><th>"Spent"</th><th>"Net"</th></tr></thead>
                    <tbody>
                        for c in &data.categories {
                            <tr class=(if q.get("category")==c.category.as_str() {"tc-selected"}else{""})>
                                <th scope="row"><a href=(ledger_link(q,&[("category",c.category.as_str()),("q",""),("page","")]))>(category_name(c.category))</a></th>
                                <td data-column="Events">(gil(c.count))</td>
                                <td data-column="Earned">
                                    <meter min="0" max=(peak) value=(c.earned) aria-label=(format!("{} income",category_name(c.category)))></meter>
                                    <span class="tc-gil">(gil(c.earned))</span>
                                </td>
                                <td data-column="Spent">
                                    <meter min="0" max=(peak) value=(c.spent) aria-label=(format!("{} spending",category_name(c.category)))></meter>
                                    <span class="tc-gil">(gil(c.spent))</span>
                                </td>
                                <td data-column="Net"><span class=(money_style(c.net))>(signed(c.net))</span></td>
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
            (day_name(day, today), net, events)
        })
        .collect::<Vec<_>>();
    // One character's ledger needn't repeat the name on every row.
    let named = data.characters.len() > 1 && q.get("character_id").is_empty();
    let span = if named { "3" } else { "2" };
    Some(markup! {
        <section id="tc-ledger" class="tc-wallet-block">
            <div class="tc-title">
                <div>
                    <h2>"Ledger"</h2>
                    <a class="tc-ledger-scope" href="#tc-balances">(chosen)" · "(if data.range==GilTimeframe::All {"All time"}else{data.range.as_str()})</a>
                </div>
                <form class="tc-controls" method="get" action="#tc-ledger">
                    for k in ["range","character_id","include_transfers","hide"] {
                        if !q.get(k).is_empty() {<input type="hidden" name=(k) value=(q.get(k))>}
                    }
                    <label>"Item, retainer or character"
                        <input type="search" name="q" value=(q.get("q")) maxlength="120" placeholder="Search transactions">
                    </label>
                    <label>"Category"
                        <select name="category">
                            <option value="">"All categories"</option>
                            for &kind in GilCategory::ALL {
                                if category==Some(kind) {
                                    <option value=(kind.as_str()) selected="selected">(category_name(kind))</option>
                                } else if !kind.is_transfer() || q.get("include_transfers")=="true" {
                                    <option value=(kind.as_str())>(category_name(kind))</option>
                                }
                            }
                        </select>
                    </label>
                    <button type="submit">"Search"</button>
                    if filtered {
                        <a href=(ledger_link(q,&[("q",""),("category",""),("page","")]))>"Clear"</a>
                    }
                </form>
            </div>
            if filtered {
                <p class="tc-dim">"These filters apply to transactions only. The charts show the full period."
                    if category==Some(GilCategory::RetainerSale) { " "<a href="/retainers/listings">"View active listings"</a> }
                </p>
            }
            if category.is_some_and(|c|c.is_transfer()) && q.get("include_transfers")!="true" {
                <p class="tc-note">"Transfers are hidden. "<a href=(ledger_link(q,&[("include_transfers","true"),("page","")]))>"Include transfers"</a>" to see this category."</p>
            } else if data.events.is_empty() && page>1 {
                <p class="tc-note">"No more transactions. "<a href=(ledger_link(q,&[("page","")]))>"Show newest"</a></p>
            } else if data.events.is_empty() {
                <p class="tc-note">"No transactions found. Try a longer period or include transfers."</p>
            } else {
                <div class="tc-scroll">
                    <table class="tc-compact" aria-label="Gil transactions">
                        <thead><tr><th>"Activity"</th>if named {<th>"Character"</th>}<th>"Time · UTC"</th><th>"Gil"</th></tr></thead>
                        for (day,net,events) in days {
                            <tbody>
                                <tr class="tc-day-row"><th colspan=(span) scope="rowgroup">(day)</th>
                                    <td>if let Some(net)=net {<span class=(money_style(net))>(signed(net))</span>}</td></tr>
                                for event in events {
                                    <tr data-category=(event.category.as_str())>
                                        <th scope="row">
                                            if let Some(item) = event.item_id {
                                                <a href=(format!("/item/{}/{}",site.world(event.home_world),item))>
                                                    <img loading="lazy" width="32" height="32" alt="" src=(icon(item))>
                                                    <span>(item_name(item))
                                                        if event.hq==Some(true) {" HQ"}
                                                        if let Some(n)=event.quantity.filter(|n|*n>1) {" × "(gil(n))}
                                                        <small>(category_name(event.category)) if let Some(seller)=&event.retainer_name {" · "(seller)}</small>
                                                    </span>
                                                </a>
                                            } else {
                                                <span class="tc-ledger-plain">(category_name(event.category))
                                                    if let Some(seller)=&event.retainer_name {<small>(seller)</small>}
                                                </span>
                                            }
                                        </th>
                                        if named {<td data-column="Character">(&event.character_name)<small>(site.world(event.home_world))</small></td>}
                                        <td data-column="Time"><time datetime=(event.observed_at.to_rfc3339())>(event.observed_at.format("%H:%M").to_string())</time></td>
                                        <td data-column="Gil"><span class=(money_style(event.net_delta))>(signed(event.net_delta))</span>
                                            // Moving gil nets to nothing. Say where it went.
                                            if event.pocket_delta!=0 && event.retainer_delta!=0 {
                                                <small>"On hand "(signed(event.pocket_delta))" · Retainers "(signed(event.retainer_delta))</small>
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
                    <span>"Page "(gil(page))</span>
                    if data.has_more_events { <a rel="next" href=(ledger_link(q,&[("page",&page.saturating_add(1).to_string())]))>"Older →"</a> }
                </nav>
            }
        </section>
    })
}

async fn characters(site: &Site<'_>, data: &GilDashboardResponse) -> Option<String> {
    let q = &site.query;
    Some(markup! {
        <section id="tc-characters" class="tc-wallet-block">
            <div class="tc-title">
                <h2>"Characters & uploads"</h2>
                <a href="/plugin">"Connect a device"</a>
            </div>
            if !data.characters.is_empty() {
                <p class="tc-chart-hint">"Pausing uploads keeps your existing history. Deleting history also pauses uploads."</p>
                <div class="tc-scroll">
                    <table class="tc-compact" aria-label="Character balances and upload settings">
                        <thead><tr><th>"Character"</th><th>"Pocket"</th><th>"Retainers"</th><th>"Balance"</th><th>"Earned"</th><th>"Spent"</th><th>"Net"</th><th>"Uploads"</th></tr></thead>
                        <tbody>
                            for c in &data.characters {
                                <tr data-character=(&c.id)>
                                    <th scope="row">
                                        <a href=(q.url(&[("character_id",&c.id),("page",""),("hide","")]))>(&c.name)" · "(site.world(c.home_world))</a>
                                        if c.claimed_character_id.is_some() {<small>"Verified"</small>}
                                        if let Some(last)=c.last_observed_at {<small>"Updated "(moment(last))</small>}
                                        else {<small>"No uploads yet"</small>}
                                        if !c.retainers.is_empty() {
                                            <details>
                                                <summary>"Retainers ("(c.retainers.len())")"</summary>
                                                <ul>for seller in &c.retainers {
                                                    <li>(&seller.name)" · "<span class="tc-gil">(gil(seller.gil))</span>
                                                    <small>(moment(seller.observed_at))</small></li>
                                                }</ul>
                                            </details>
                                        }
                                    </th>
                                    <td data-column="Pocket"><span class="tc-gil">(gil(c.pocket_gil))</span></td>
                                    <td data-column="Retainers"><span class="tc-gil">(gil(c.retainer_gil))</span></td>
                                    <td data-column="Balance"><span class="tc-gil tc-price">(gil(c.total_gil))</span></td>
                                    <td data-column="Earned"><span class="tc-gil">(gil(c.period_earned))</span></td>
                                    <td data-column="Spent"><span class="tc-gil">(gil(c.period_spent))</span></td>
                                    <td data-column="Net"><span class=(money_style(c.period_net))>(signed(c.period_net))</span></td>
                                    <td data-column="Uploads">
                                        <span class=(if c.gil_enabled{"tc-gain"}else{"tc-dim"})>(if c.gil_enabled{"On"}else{"Paused"})</span>
                                        <button type="button" class="tc-view-button" data-consent=(if c.gil_enabled{"pause"}else{"resume"}) hidden="hidden">
                                            (if c.gil_enabled{"Pause"}else{"Resume"})
                                        </button>
                                        <button type="button" class="tc-view-button" data-consent="delete" hidden="hidden">"Delete history"</button>
                                    </td>
                                </tr>
                            }
                        </tbody>
                    </table>
                </div>
                <p class="tc-note" id="tc-consent-fallback"><a href="?full=1">"Open upload controls and data deletion"</a></p>
                <button type="button" class="tc-view-button" data-consent="all" hidden="hidden">"Delete all gil history"</button>
                <dialog id="tc-consent" class="tc-consent-dialog" aria-labelledby="tc-consent-title" aria-describedby="tc-consent-info">
                    <h2 id="tc-consent-title">"Gil history"</h2>
                    <p id="tc-consent-info"></p>
                    <output role="status" aria-live="polite"></output>
                    <div class="tc-controls">
                        <button type="button" value="cancel" autofocus="autofocus">"Cancel"</button>
                        <button type="button" value="confirm">"Confirm"</button>
                    </div>
                </dialog>
            } else {
                <p class="tc-note">"Connect a character to see its balance here."</p>
            }
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_named_the_way_people_say_them() {
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        assert_eq!(day_name(day(22), day(22)), "Today");
        assert_eq!(day_name(day(21), day(22)), "Yesterday");
        assert_eq!(day_name(day(19), day(22)), "Saturday, Dec 19");
        let old = chrono::NaiveDate::from_ymd_opt(2025, 11, 3).unwrap();
        assert_eq!(day_name(old, day(22)), "Nov 3, 2025");
    }
}
