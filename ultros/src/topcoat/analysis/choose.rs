//! No initial market. Keep any bookmarked strategy, but don't evaluate it
//! or fetch a ranking until the player has picked an actual world.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use ultros_app::i18n::{Locale, td_string};

pub(super) fn purpose_in(locale: Locale, tool: &str) -> &'static str {
    if locale == Locale::en {
        return match tool {
            "flip-finder" => {
                "Choose where you’ll sell. Compare purchase prices on other worlds against sales here."
            }
            "vendor-resale" => {
                "Find items you can buy from an NPC and sell on this world’s market board."
            }
            "vendor-sell" => "Find listings that cost less than an NPC will pay you.",
            "recipe-analyzer" => {
                "Choose where you’ll sell your crafts. You can price ingredients across worlds."
            }
            "fc-crafting-analyzer" => {
                "Compare workshop parts and materials at this world’s prices."
            }
            "leve-analyzer" => "Compare leve rewards with the cost of each turn-in.",
            "venture-analyzer" => "See which items your retainers can bring back for the most gil.",
            "scrip-sources" => "Compare the cost per scrip of crafting and gathering turn-ins.",
            _ => "Track changes in prices and sales on a world’s market board.",
        };
    }
    match tool {
        "flip-finder" => td_string!(locale, flip_finder_tool_summary),
        "vendor-resale" => td_string!(locale, vendor_resale_tool_summary_v2),
        "vendor-sell" => td_string!(locale, vendor_sell_tool_summary),
        "recipe-analyzer" => td_string!(locale, recipe_analyzer_tool_summary),
        "fc-crafting-analyzer" => td_string!(locale, fc_crafting_tool_summary),
        "leve-analyzer" => td_string!(locale, leve_analyzer_tool_summary),
        "venture-analyzer" => td_string!(locale, venture_analyzer_tool_summary),
        "scrip-sources" => td_string!(locale, scrip_sources_summary),
        _ => td_string!(locale, trends_tool_summary),
    }
}

// Keep the two starting points directly reachable on a phone. The same
// links become a single row on a wide screen, including without scripting.
#[component]
pub(super) async fn tabs(
    cx: &Cx,
    locale: Locale,
    tool: &str,
    world: Option<&str>,
    q: &Query,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let nav_aria = if is_en {
        "Analysis tools"
    } else {
        td_string!(locale, side_nav_tools)
    };
    let more_tools = if is_en {
        "More tools"
    } else {
        td_string!(locale, online_more)
    };
    let link = move |key: &str| match world {
        _ if key == tool => q.url(&[]),
        Some(world) => q.nav(format!("/{key}/{world}")).into_owned(),
        None => q.nav(format!("/{key}")).into_owned(),
    };
    fn quick(key: &str) -> bool {
        matches!(key, "flip-finder" | "recipe-analyzer")
    }
    let more = TOOLS.into_iter().filter(|(key, _)| !quick(key));
    let selected = more
        .clone()
        .find(|(key, _)| *key == tool)
        .map(|(key, _)| tool_title_in(locale, key));
    Ok(view! {
        <nav class="tc-tabs tc-section-tabs" aria-label=(nav_aria)>
            for (key, _) in TOOLS.into_iter().filter(|(key,_)|quick(key)) {
                <a (crate::topcoat::intent(cx, link(key))) aria-current=((key==tool).to_string())>(tool_title_in(locale, key))</a>
            }
            <details>
                <summary data-selected=(selected.is_some().to_string())>(selected.unwrap_or(more_tools))</summary>
                <div>
                    for (key, _) in more {
                        let subtitle = if is_en {
                            match key {
                                "vendor-resale" => "Buy from NPCs",
                                "vendor-sell" => "Sell to NPCs",
                                "fc-crafting-analyzer" => "Workshop materials",
                                "leve-analyzer" => "Turn-in rewards",
                                "trends" => "Prices and sales",
                                "scrip-sources" => "Cost per scrip",
                                _ => "Retainer rewards",
                            }
                        } else {
                            match key {
                                "vendor-resale" => td_string!(locale, vendor_resale_desc),
                                "vendor-sell" => td_string!(locale, vendor_sell_desc),
                                "fc-crafting-analyzer" => td_string!(locale, fc_crafting_desc),
                                "leve-analyzer" => td_string!(locale, leve_analyzer_desc),
                                "trends" => td_string!(locale, market_trends_desc),
                                "scrip-sources" => td_string!(locale, scrip_sources_desc),
                                _ => td_string!(locale, venture_analyzer_desc),
                            }
                        };
                        <a (crate::topcoat::intent(cx, link(key))) aria-current=((key==tool).to_string()) title=(purpose_in(locale, key))>
                            (tool_title_in(locale, key))
                            <small>(subtitle)</small>
                        </a>
                    }
                </div>
            </details>
        </nav>
    })
}

fn market_fields<'a>(q: &'a Query, original: &Query) -> Vec<(&'a str, &'a str)> {
    let mut fields =
        q.0.iter()
            .filter(|(key, _)| !matches!(key.as_str(), "page" | "world" | "full"))
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>();
    // Changing markets starts on page one. Keep an explicit reset explicit
    // even when translation removed the last filter before the chooser.
    if fields.iter().all(|(key, _)| *key == "lang") {
        if original.get("v") == "1" {
            fields.push(("v", "1"));
        } else if original.0.contains_key("page") {
            fields.push(("page", "1"));
        }
    }
    fields
}

pub(super) async fn market(
    site: &Site<'_>,
    tool: &str,
    title: &str,
    q: &Query,
    zone: &str,
) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let choose_world = if is_en {
        "Choose a world"
    } else {
        td_string!(locale, a11y_choose_world)
    };
    let choose_market_aria = if is_en {
        "Choose a market"
    } else {
        td_string!(locale, a11y_choose_world)
    };
    let where_heading = if is_en {
        "Where will you trade?"
    } else {
        td_string!(locale, choose_a_world_to_get_started)
    };
    let all_worlds_aria = if is_en {
        "All worlds"
    } else {
        td_string!(locale, worlds)
    };
    let find_world = if is_en {
        "Find a world"
    } else {
        td_string!(locale, a11y_choose_world)
    };
    let analyze_btn = if is_en {
        "Analyze"
    } else {
        td_string!(locale, lists_shop_confirm_route)
    };
    let browse_region = if is_en {
        "Browse by region"
    } else {
        td_string!(locale, home_region_picker_label)
    };
    let worlds_word = if is_en {
        "worlds"
    } else {
        td_string!(locale, worlds)
    };
    let regions = &site.state.world_helper.world_data().regions;
    let selected = regions
        .iter()
        .find(|area| {
            area.name == zone
                || area
                    .datacenters
                    .iter()
                    .any(|dc| dc.name == zone || dc.worlds.iter().any(|w| w.name == zone))
        })
        .or_else(|| regions.iter().find(|area| area.name == "North-America"))
        .or_else(|| regions.first())?
        .id;
    let fields = market_fields(q, &site.query);
    let saved_views_label = if is_en {
        "Saved views"
    } else {
        td_string!(locale, analyzer_saved_views)
    };
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-analysis">
            <div class="tc-title">
                <div><h1>(title)<i>" · "</i><span>(choose_world)</span></h1><p class="tc-deck">(purpose_in(locale, tool))</p></div>
                <button type="button" class="tc-view-button tc-saved-views" aria-haspopup="dialog" hidden="hidden">(saved_views_label)</button>
            </div>
            tabs(locale:locale,tool:tool,world:None,q:q)
            <section id="tc-market-choice" aria-label=(choose_market_aria)>
                <div class="tc-choose-title">
                    <h2>(where_heading)</h2>
                    <form action=(format!("/{tool}")) method="get" data-tc-browse="true" class="tc-controls tc-choose-world">
                        for (key,value) in &fields {<input type="hidden" name=(key) value=(value)>}
                        <select name="world" data-place="true" required="required" aria-label=(all_worlds_aria)>
                            <option value="">(find_world)</option>
                            world_options(site:site,selected:"")
                        </select>
                        <button type="submit">(analyze_btn)</button>
                    </form>
                </div>
                <form action=(format!("/{tool}")) id="tc-choose-area" method="get" data-tc-browse="true">
                    for (key,value) in &fields {<input type="hidden" name=(key) value=(value)>}
                </form>
                <fieldset class="tc-area-grid">
                    <legend>(browse_region)</legend>
                    for area in regions {
                        <label>
                            <input type="radio" name="tc-region" value=(&area.name) checked=(area.id==selected)
                                aria-controls=(format!("tc-region-{}",area.id))>
                            (area.name.replace('-', " "))
                        </label>
                        <div id=(format!("tc-region-{}",area.id)) class="tc-data-centers">
                            for dc in &area.datacenters {
                                <section>
                                    <h2>(&dc.name)<small>(dc.worlds.len())" "(worlds_word)</small></h2>
                                    for world in &dc.worlds {
                                        <button type="submit" form="tc-choose-area" name="world" value=(&world.name)>
                                            (&world.name)
                                        </button>
                                    }
                                </section>
                            }
                        </div>
                    }
                </fieldset>
                if is_en {
                    <p class="tc-dim">"This choice applies to this view. "<a href=(q.nav("/settings"))>"Save a home world"</a>" to open every analyzer there."</p>
                } else {
                    <p class="tc-dim"><a href=(q.nav("/settings"))>(td_string!(locale, set_home_world))</a>" — "(td_string!(locale, home_world_desc))</p>
                }
            </section>
        </section>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        format!("{title} · {choose_world}"),
        purpose_in(locale, tool).into(),
        content,
    );
    page.styles = &["fields"];
    page.classic_href = advanced::url(tool, "", q);
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooser_keeps_explicit_resets_but_restarts_pagination_on_market_change() {
        let query = |url: &str| Query::parse(&url.parse().unwrap());
        let empty = query("/?lang=de");
        assert_eq!(market_fields(&empty, &empty), [("lang", "de")]);
        let reset = query("/?lang=de&page=1");
        assert_eq!(
            market_fields(&reset, &reset),
            [("lang", "de"), ("page", "1")]
        );
        let classic = query("/?lang=de&v=1");
        assert_eq!(
            market_fields(&empty, &classic),
            [("lang", "de"), ("v", "1")]
        );
        let search = query("/?lang=de&page=3&q=Iron");
        assert_eq!(
            market_fields(&search, &search),
            [("lang", "de"), ("q", "Iron")]
        );
    }
}
