//! Marketable equipment, backed by the same grouping as the full grid.
use super::*;
use crate::web::agent::prices_for_items;
pub(super) mod sets;

pub(super) async fn gear(
    site: &Site<'_>,
    user: Option<&UserData>,
    job: &str,
    level: Option<&str>,
    zone: &str,
) -> Option<Page> {
    let q = &site.query;
    let (abbr, mut groups) = ultros_app::marketable_job_sets(xiv_gen_db::data(), job)?;
    let abbr = abbr.as_str();
    if let Some(raw) = level {
        let ilvl = raw.parse::<i32>().ok()?;
        groups.retain(|g| g.ilvl == ilvl);
        groups.truncate(1);
    }
    if groups.is_empty() {
        return None;
    }
    let name = match (q.get("market"), q.get("world")) {
        ("", "") => zone,
        ("", world) | (world, "") => world,
        (one, other) if one == other => one,
        _ => return None,
    };
    let scope = site.state.world_helper.lookup_world_by_name(name)?;
    let name = scope.get_name();
    if level.is_some() {
        return sets::detail(site, user, abbr, groups.remove(0), name).await;
    }
    let count = groups.len();
    let page_no = q.page(count, 25);
    let visible = &groups[(page_no - 1) * 25..(page_no * 25).min(count)];
    let prices = prices_for_items(
        site.state,
        name,
        visible
            .iter()
            .flat_map(|g| g.items.iter().map(|piece| piece.id.0))
            .collect(),
    )
    .await
    .ok();
    let prices = prices.as_ref();
    let per_item = |id: i32, hq: bool| {
        let choices = prices.as_ref()?.find_matching_listings(id);
        if hq {
            choices.hq
        } else {
            choices.chosen(false)
        }
    };
    let total = |ids: &[i32], hq: bool| {
        let (mut count, mut sum) = (0usize, 0i64);
        for &id in ids {
            if let Some(listing) = per_item(id, hq) {
                count += 1;
                sum += i64::from(listing.price);
            }
        }
        if count == 0 {
            "—".to_owned()
        } else if count == ids.len() {
            gil(sum)
        } else {
            format!("{} ({count}/{})", gil(sum), ids.len())
        }
    };
    let title = format!("{abbr} gear sets");
    let heading = title.as_str();
    let content = markup! {cx;
        <section>
            <div class="tc-title"><div><a (crate::topcoat::intent(cx, format!("/items?world={name}")))>"← Item explorer"</a><h1>(heading)</h1></div>
            <form method="get" data-tc-browse="true" class="tc-controls">
                <label>"Market"<select name="market" data-place="true"><option value=(name)>(name)</option>
                    for region in &site.state.world_helper.world_data().regions {
                        <optgroup label=(&region.name)><option value=(&region.name)>(&region.name)" · All worlds"</option>
                            for dc in &region.datacenters {
                                <option value=(&dc.name)>(&dc.name)" · DC"</option>
                                for w in &dc.worlds {<option value=(&w.name)>(&w.name)</option>}
                            }
                        </optgroup>
                    }
                </select></label><button>"Update"</button>
            </form></div>
            if prices.is_none() {<p class="tc-note">"Prices are unavailable. " <a (crate::topcoat::intent(cx, q.url(&[])))>"Retry prices"</a></p>}
            <p class="tc-dim">"Select a set to compare equipment, ingredients and home prices. Partial totals show the number of pieces priced."</p>
        </section>
    };
    let secondary = markup! {cx;
        <section>
                <div class="tc-scroll"><table>
                    <thead><tr><th>"Set"</th><th>"Item level"</th><th>"Equip level"</th><th>"Pieces"</th><th>"Best price"</th><th>"HQ only"</th></tr></thead>
                    <tbody>
                    for group in visible {
                        <tr><th><a href=(format!("/items/jobset/{abbr}/set/{}?market={name}",group.ilvl))>
                            if let Some(first)=group.items.first(){<img alt="" width="36" height="36" loading="lazy" src=(icon(first.id.0))>}
                            (&group.stem)</a></th>
                            <td>(group.ilvl)</td><td>(group.level_equip.map(gil).unwrap_or("—".into()))</td><td>(group.items.len())</td>
                            for hq in [false,true] {let value = total(&group.items.iter().map(|i|i.id.0).collect::<Vec<_>>(),hq); <td class=(if value!="—"{"tc-gil"}else{""})>(value)</td>}
                        </tr>
                    }
                    </tbody>
                </table></div>
                <nav class="tc-pager" aria-label="Gear pages">
                    if page_no>1{<a (crate::topcoat::intent(cx, q.url(&[("page",&(page_no-1).to_string())])))>"← Previous"</a>}
                    <span>"Page "(page_no)" of "(count.div_ceil(25))</span>
                    if page_no*25<count{<a (crate::topcoat::intent(cx, q.url(&[("page",&(page_no+1).to_string())])))>"Next →"</a>}
                </nav>
        </section>
    };
    let mut page = site.page(
        title,
        format!("{abbr} equipment prices for {name}."),
        content,
    );
    page.secondary = secondary.into();
    Some(page)
}
