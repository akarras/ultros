//! No initial market. Keep any bookmarked strategy, but don't evaluate it
//! or fetch a ranking until the player has picked an actual world.
use super::*;

fn purpose(tool: &str) -> &'static str {
    match tool {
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
        "fc-crafting-analyzer" => "Compare workshop parts and materials at this world’s prices.",
        "leve-analyzer" => "Compare leve rewards with the cost of each turn-in.",
        "venture-analyzer" => "See which items your retainers can bring back for the most gil.",
        "scrip-sources" => "Compare the cost per scrip of crafting and gathering turn-ins.",
        _ => "Track changes in prices and sales on a world’s market board.",
    }
}

pub(super) async fn market(
    site: &Site<'_>,
    tool: &str,
    title: &str,
    q: &Query,
    zone: &str,
) -> Option<Page> {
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
    let mut worlds = site.worlds().collect::<Vec<_>>();
    worlds.sort_unstable();
    let fields =
        q.0.iter()
            .filter(|(key, _)| !matches!(key.as_str(), "page" | "world" | "full"))
            .collect::<Vec<_>>();
    let advanced = advanced::url(tool, "", q);
    let content = markup! {
        <section id="tc-analysis">
            <div class="tc-title">
                <div><small>"MARKET ANALYZER"</small><h1>(title)<i>" · "</i><span>"Choose a world"</span></h1></div>
                <a href=(&advanced) aria-label="Advanced table">"Advanced"<span class="tc-classic-label">" table"</span>" ↗"</a>
            </div>
            <nav class="tc-tabs tc-section-tabs" aria-label="Analysis tools">
                for (key,label) in TOOLS {
                    <a href=(format!("/{key}")) aria-current=((key==tool).to_string())>(label)</a>
                }
            </nav>
            <section id="tc-market-choice" aria-label="Choose a market">
                <div class="tc-choose-title">
                    <p>(purpose(tool))</p>
                    <form action=(format!("/{tool}")) method="get" class="tc-controls tc-choose-world">
                        for (key,value) in &fields {<input type="hidden" name=(key) value=(value)>}
                        <select name="world" required="required" aria-label="All worlds">
                            <option value="">"Find a world"</option>
                            for w in worlds {<option value=(w)>(w)</option>}
                        </select>
                        <button type="submit">"Analyze"</button>
                    </form>
                </div>
                <form action=(format!("/{tool}")) id="tc-choose-area" method="get">
                    for (key,value) in &fields {<input type="hidden" name=(key) value=(value)>}
                </form>
                <fieldset class="tc-area-grid">
                    <legend>"Browse by region"</legend>
                    for area in regions {
                        <label>
                            <input type="radio" name="tc-region" value=(&area.name) checked=(area.id==selected)
                                aria-controls=(format!("tc-region-{}",area.id))>
                            (area.name.replace('-', " "))
                        </label>
                        <div id=(format!("tc-region-{}",area.id)) class="tc-data-centers">
                            for dc in &area.datacenters {
                                <section>
                                    <h2>(&dc.name)<small>(dc.worlds.len())" worlds"</small></h2>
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
                <p class="tc-dim">"This choice applies to this view. "<a href="/settings">"Save a home world"</a>" to open every analyzer there."</p>
            </section>
        </section>
    };
    let mut page = site.page(
        format!("{title} · Choose a world"),
        purpose(tool).into(),
        content,
    );
    page.styles = &["fields"];
    Some(page)
}
