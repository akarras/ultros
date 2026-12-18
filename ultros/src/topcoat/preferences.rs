//! Browser preferences use the same names and formats as the full client.
//! Each section saves independently so a stale tab cannot reset another
//! part of a player's configuration.
use super::*;
use ::topcoat::{
    context::{Cx, context},
    router::request::headers,
    runtime::{shard, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use ultros_app::{
    recipe_report::CrafterLevels,
    workspace::{
        DALAMUD_COOKIE, MARKET_BETA_EXIT, MARKET_BETA_GAPS, MARKET_BETA_SUMMARY, ThemeMode,
        ThemePalette, language_options, setup_available,
    },
};

pub(crate) mod save;

const SAVE: &str = "/market-beta/preferences";
const MODES: [(&str, &str); 3] = [("dark", "Dark"), ("light", "Light"), ("system", "System")];

pub(super) async fn render(site: &Site<'_>, welcome: bool, zone: &str) -> Option<Page> {
    let preference = |name: &str| cookie(site.headers, name);
    let level: CrafterLevels = preference("CRAFTER_LEVELS")
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    let mode: ThemeMode = preference("theme_mode")
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    let palette: ThemePalette = preference("theme_palette")
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    let home = site.home.unwrap_or_default();
    let region = preference("PRICE_ZONE")
        .filter(|p| site.state.world_helper.lookup_world_by_name(p).is_some())
        .map(|_| zone)
        .unwrap_or_default();
    let labs = preference(DALAMUD_COOKIE).as_deref() == Some("true");
    let hidden = preference("HIDE_ADS").as_deref() == Some("true");
    let plugin = !welcome
        && labs
        && plugin::info(site)
            .await
            .as_ref()
            .is_some_and(setup_available);
    let saved = site.query.get("saved");
    let title = if welcome {
        "Welcome to Ultros"
    } else {
        "Settings"
    };
    let section = if welcome { "welcome" } else { "worlds" };
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-preferences" data-setup=(welcome.to_string())>
            <div class="tc-title">
                <div><small>"This browser"</small><h1>(title)</h1></div>
                if !welcome {<a href="/profile">"Account & characters →"</a>}
            </div>
            if welcome{
                <p>"Pick your home world to see local prices and find items to bring back from other worlds. You can change these choices in Settings."</p>
            }else{
                <nav class="tc-tabs" aria-label="Settings">
                    <a href="#worlds">"Market"</a><a href="#appearance">"Appearance"</a>
                    <a href="#levels">"Crafters"</a><a href="#ads">"Ads"</a><a href="#labs">"Labs"</a>
                </nav>
            }
            <form id="worlds" class="tc-preference" action=(SAVE) method="post">
                <input type="hidden" name="section" value=(section)>
                <div class="tc-title">
                    <h2>"Market & language"</h2>
                    if saved=="worlds"{ <span role="status">"Saved"</span> }
                </div>
                <div class="tc-controls">
                    market_fields(state:site.state,home:home,region:region,welcome:welcome)
                    <label>"Language"
                        <select name="language" aria-describedby="tc-locale-hint">
                            for (code,native,name) in language_options() {
                                <option value=(code) selected=(code=="en")>(native) if native!=name {" · "(name)}</option>
                            }
                        </select>
                    </label>
                </div>
                <p>"Your home world is where you sell. Your price zone determines where Ultros looks for deals."</p>
                <p id="tc-locale-hint">"Languages other than English open the translated classic site."</p>
                <div class="tc-controls">
                    <button type="submit">(if welcome {"Start exploring"}else{"Save market & language"})</button>
                    if welcome { <a href="/">"Skip for now"</a> } else { <a href="/items">"Explore items →"</a> }
                </div>
            </form>
            if !welcome {
                <form id="appearance" class="tc-preference" action=(SAVE) method="post">
                    <input type="hidden" name="section" value="appearance">
                    <div class="tc-title">
                        <h2>"Appearance"</h2>
                        if saved=="appearance"{<span role="status">"Saved"</span>}
                    </div>
                    <fieldset class="tc-theme-modes">
                        <legend>"Mode"</legend>
                        for (key,label) in MODES {
                            <label><input type="radio" name="mode" value=(key) checked=(mode.as_str()==key)>(label)</label>
                        }
                    </fieldset>
                    <fieldset class="tc-theme-grid">
                        <legend>"Color palette"</legend>
                        for p in ThemePalette::ALL {
                            <label class="palette-option">
                                <input type="radio" name="palette" value=(p.as_str()) checked=(p==palette)>
                                <span class="palette-card">
                                    <span class="palette-swatch" data-palette=(p.as_str()) aria-hidden="true"></span>
                                    <span>(p.label())</span><span class="palette-check" aria-hidden="true">"✓"</span>
                                </span>
                            </label>
                        }
                    </fieldset>
                    <p role="status" id="tc-theme-status"></p>
                    <div class="tc-controls"><button type="submit">"Save appearance"</button></div>
                </form>
                <form id="levels" class="tc-preference" action=(SAVE) method="post">
                    <input type="hidden" name="section" value="levels">
                    <div class="tc-title"><h2>"Crafter levels"</h2>
                        if saved=="levels"{<span role="status">"Saved"</span>}
                    </div>
                    <p>"Limit recipes to your job levels. Set a job to 0 to leave it out."</p>
                    <div class="tc-controls">
                        for (key,label,n) in [
                            ("carpenter","Carpenter",level.carpenter),("blacksmith","Blacksmith",level.blacksmith),
                            ("armorer","Armorer",level.armorer),("goldsmith","Goldsmith",level.goldsmith),
                            ("leatherworker","Leatherworker",level.leatherworker),("weaver","Weaver",level.weaver),
                            ("alchemist","Alchemist",level.alchemist),("culinarian","Culinarian",level.culinarian)
                        ] {
                            <label>(label)<input required="required" type="number" min="0" max="100" name=(key) value=(n.clamp(0,100))></label>
                        }
                    </div>
                    <div class="tc-controls">
                        <button type="submit">"Save levels"</button>
                        <a href="/recipe-analyzer">"Recipe analyzer →"</a>
                    </div>
                </form>
                <form id="ads" class="tc-preference" action=(SAVE) method="post">
                    <input type="hidden" name="section" value="ads">
                    <div class="tc-title"><h2>"Advertising"</h2>
                        if saved=="ads"{<span role="status">"Saved"</span>}
                    </div>
                    <p>"Ads help cover server costs. You can hide them on this browser."</p>
                    <div class="tc-controls">
                        <label>"Ad preference"
                            <select name="hidden"><option value="false" selected=(!hidden)>"Show ads"</option><option value="true" selected=(hidden)>"Hide ads"</option></select>
                        </label>
                        <button type="submit">"Save ad preference"</button><a href="/privacy">"Privacy policy"</a>
                    </div>
                </form>
                <div class="tc-preference" id="labs" tabindex="-1">
                    <div class="tc-title"><h2>"Labs"</h2>
                        if saved=="plugin"{<span role="status">"Saved"</span>}
                    </div>
                    <form action=(SAVE) method="post" data-testid="market-beta-setting" class="market-beta-setting">
                        <input type="hidden" name="section" value="classic">
                        <div class="market-beta-header">
                            <h3 id="market-beta-title">"Topcoat beta"</h3>
                            <button type="submit" class="market-beta-switch" role="switch" aria-checked="true"
                                aria-labelledby="market-beta-title" aria-describedby="market-beta-action market-beta-help">
                                <span class="market-beta-track" aria-hidden="true"></span>
                                <span id="market-beta-action">"Return to classic Ultros"</span>
                            </button>
                        </div>
                        <p>(MARKET_BETA_SUMMARY)</p>
                        <div class="market-beta-gaps">
                            <h4>"What still opens in classic"</h4>
                            <ul>for gap in MARKET_BETA_GAPS {<li>(gap)</li>}</ul>
                        </div>
                        <p id="market-beta-help">(MARKET_BETA_EXIT)</p>
                    </form>
                    <form action=(SAVE) method="post" data-testid="dalamud-labs-setting">
                        <input type="hidden" name="section" value="plugin">
                        <h3>"Dalamud plugin"</h3>
                        <p>"Show plugin setup links when available. Device pairing is a separate step."</p>
                        <div class="tc-controls">
                            <label>"Plugin tools"<select name="enabled">
                                <option value="false" selected=(!labs)>"Off"</option><option value="true" selected=(labs)>"On"</option>
                            </select></label>
                            <button type="submit">"Save plugin setting"</button>
                            if plugin {<a href="/plugin">"Set up Dalamud →"</a>}
                        </div>
                    </form>
                </div>
            }
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(
        title.into(),
        "Set your preferred Ultros market, language, appearance and crafting levels.".into(),
        content,
    ))
}

#[component]
async fn market_fields(
    cx: &Cx,
    state: &WebState,
    home: &str,
    region: &str,
    welcome: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <label>"Home world"
            <select name="home" data-value=(home) data-place="true" required=(welcome)>
                <option value="">(if welcome{"Choose a world"}else{"Not set"})</option>
                for area in &state.world_helper.world_data().regions {
                    for dc in &area.datacenters {
                        <optgroup label=(format!("{} · {}",area.name,dc.name))>
                            for w in &dc.worlds {
                                <option value=(&w.name) selected=(w.name==home)>(&w.name)</option>
                            }
                        </optgroup>
                    }
                }
            </select>
        </label>
        <label>"Price zone"
            <select name="zone" data-value=(region) data-place="true">
                <option value="">"Automatic"</option>
                for area in &state.world_helper.world_data().regions {
                    <optgroup label=(&area.name)>
                        <option value=(&area.name) selected=(area.name==region)>(&area.name)" · Region"</option>
                        for dc in &area.datacenters {
                            <option value=(&dc.name) selected=(dc.name==region)>(&dc.name)" · DC"</option>
                            for w in &dc.worlds {
                                <option value=(&w.name) selected=(w.name==region)>(&w.name)</option>
                            }
                        }
                    </optgroup>
                }
            </select>
        </label>
    })
}

#[component]
pub(super) async fn defaults(cx: &Cx) -> ::topcoat::Result<impl View> {
    let opened = signal(cx, || false);
    Ok(HoistView::new(view! {
        <dialog id="tc-worlds" aria-labelledby="tc-world-heading" @toggle=$(|_e| { if !opened.get() { opened.set(true); } })>
            <div class="tc-title"><h2 id="tc-world-heading">"Market defaults"</h2>
                <form method="dialog"><button>"Close"</button></form>
            </div>
            market_defaults(open:$(opened.get()))
            <a href="/settings">"All settings →"</a>
        </dialog>
    }))
}

#[shard("/market-beta/market-defaults")]
pub(super) async fn market_defaults(cx: &Cx, open: bool) -> ::topcoat::Result<impl View> {
    // Read defaults from this request. No market or cookie data is trusted
    // from the caller, and a closed dialog costs no directory lookup.
    let fields = open.then(|| {
        let state = context::<WebState>(cx);
        let read = |key| {
            cookie(headers(cx), key)
                .and_then(|name| {
                    state
                        .world_helper
                        .lookup_world_by_name(&name)
                        .map(|w| w.get_name().to_owned())
                })
                .unwrap_or_default()
        };
        (state, read("HOME_WORLD"), read("PRICE_ZONE"))
    });
    Ok(view! {
        if let Some((state,home,zone))=fields {
            <p>"Your home world sets the default for analyzers. The price zone controls item and gear prices."</p>
            <form id="tc-world-form" class="tc-controls" action="/settings">
                market_fields(state:state,home:&home,region:&zone,welcome:false)
                <button>"Save defaults"</button>
            </form>
        } else {
            <p role="status">"Loading worlds…"</p>
        }
    })
}
