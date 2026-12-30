//! Browser preferences use the same names and formats as the full client.
//! Each section saves independently so a stale tab cannot reset another
//! part of a player's configuration.
use super::*;
use ::topcoat::{
    context::{Cx, context, try_context},
    router::request::{self, headers},
    runtime::{shard, signal},
    view::{HoistView, View, ViewExt, component, view},
};
use leptos_i18n::Locale as _;
use ultros_api_types::world_helper::{AnySelector, WorldHelper};
use ultros_app::{
    i18n::{Locale, td_string},
    recipe_report::CrafterLevels,
    workspace::{
        DALAMUD_COOKIE, MARKET_BETA_EXIT, MARKET_BETA_GAPS, MARKET_BETA_SUMMARY, ThemeMode,
        ThemePalette, language_options, setup_available,
    },
};

pub(crate) mod save;

const SAVE: &str = "/market-beta/preferences";

fn crafter_label(data: &'static xiv_gen::Data, craft_type: i32) -> String {
    let (_, raw) = i18n::craft_type_info_in(data, craft_type);
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn shard_locale(cx: &Cx) -> Locale {
    let hdrs = headers(cx);
    let mut req_query = Query::parse(request::uri(cx));
    if req_query.get("lang").is_empty()
        && let Some(referer) = hdrs
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.parse::<axum::http::Uri>().ok())
    {
        let ref_query = Query::parse(&referer);
        if !ref_query.get("lang").is_empty() {
            req_query = ref_query;
        }
    }
    let region = try_context::<String>(cx)
        .map(String::as_str)
        .unwrap_or("North-America");
    i18n::resolve_locale(&req_query, hdrs, region)
}

#[component]
async fn language_select(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let selected_lang = locale.as_str();
    let label = td_string!(locale, language);
    Ok(view! {
        <label>(label)
            <select name="language" aria-describedby="tc-locale-hint">
                for (code,native,name) in language_options() {
                    <option value=(code) selected=(code==selected_lang)>(native) if native!=name {" · "(name)}</option>
                }
            </select>
        </label>
    })
}

pub(super) async fn render(site: &Site<'_>, welcome: bool, zone: &str) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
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
        td_string!(locale, welcome_heading)
    } else {
        td_string!(locale, settings)
    };
    let section = if welcome { "welcome" } else { "worlds" };
    let browser_eyebrow = if is_en {
        "This browser"
    } else {
        td_string!(locale, guest_alert_device_label)
    };
    let account_link_label = if is_en {
        "Account & characters →".to_owned()
    } else {
        format!("{} →", td_string!(locale, profile_settings))
    };
    let welcome_intro = if is_en {
        "Pick your home world to see local prices and find items to bring back from other worlds. You can change these choices in Settings."
    } else {
        td_string!(locale, welcome_why_home_world_body)
    };
    let settings_aria = td_string!(locale, settings);
    let tab_market = if is_en {
        "Market"
    } else {
        td_string!(locale, analyzer_picker_group_market)
    };
    let tab_appearance = if is_en {
        "Appearance"
    } else {
        td_string!(locale, theme_title)
    };
    let tab_crafters = if is_en {
        "Crafters"
    } else {
        td_string!(locale, crafter_levels_title)
    };
    let tab_ads = if is_en {
        "Ads"
    } else {
        td_string!(locale, ads_label)
    };
    let tab_labs = td_string!(locale, labs_title);
    let saved_badge = td_string!(locale, side_nav_saved);
    let market_lang_heading = if is_en {
        "Market & language"
    } else {
        td_string!(locale, world_settings)
    };
    let market_help = if is_en {
        "Your home world is where you sell. Your price zone determines where Ultros looks for deals."
    } else {
        td_string!(locale, settings_tool_context)
    };
    let locale_hint = td_string!(locale, language_desc);
    let market_submit = if welcome {
        if is_en {
            "Start exploring"
        } else {
            td_string!(locale, welcome_continue_cta)
        }
    } else if is_en {
        "Save market & language"
    } else {
        td_string!(locale, save)
    };
    let skip_label = td_string!(locale, welcome_skip_for_now);
    let explore_link = if is_en {
        "Explore items →".to_owned()
    } else {
        format!("{} →", td_string!(locale, item_explorer_title_main))
    };
    let mode_legend = td_string!(locale, theme_mode_label);
    let localized_modes = [
        ("dark", td_string!(locale, theme_mode_dark)),
        ("light", td_string!(locale, theme_mode_light)),
        ("system", td_string!(locale, theme_mode_system)),
    ];
    let palette_legend = if is_en {
        "Color palette"
    } else {
        td_string!(locale, theme_palette_label)
    };
    let save_appearance_btn = if is_en {
        "Save appearance"
    } else {
        td_string!(locale, save)
    };
    let crafter_heading = if is_en {
        "Crafter levels"
    } else {
        td_string!(locale, crafter_levels_title)
    };
    let crafter_help = if is_en {
        "Limit recipes to your job levels. Set a job to 0 to leave it out."
    } else {
        td_string!(locale, crafter_levels_help)
    };
    let crafters = [
        ("carpenter", crafter_label(site.data, 0), level.carpenter),
        ("blacksmith", crafter_label(site.data, 1), level.blacksmith),
        ("armorer", crafter_label(site.data, 2), level.armorer),
        ("goldsmith", crafter_label(site.data, 3), level.goldsmith),
        (
            "leatherworker",
            crafter_label(site.data, 4),
            level.leatherworker,
        ),
        ("weaver", crafter_label(site.data, 5), level.weaver),
        ("alchemist", crafter_label(site.data, 6), level.alchemist),
        ("culinarian", crafter_label(site.data, 7), level.culinarian),
    ];
    let save_levels_btn = if is_en {
        "Save levels"
    } else {
        td_string!(locale, save)
    };
    let recipe_analyzer_link = if is_en {
        "Recipe analyzer →".to_owned()
    } else {
        format!("{} →", td_string!(locale, recipe_analyzer))
    };
    let ads_heading = if is_en {
        "Advertising"
    } else {
        td_string!(locale, ad_settings)
    };
    let ads_help = if is_en {
        "Ads help cover server costs. You can hide them on this browser."
    } else {
        td_string!(locale, ad_disclaimer_body)
    };
    let ads_pref_label = if is_en {
        "Ad preference"
    } else {
        td_string!(locale, ads_label)
    };
    let show_ads_opt = if is_en {
        "Show ads"
    } else {
        td_string!(locale, ads_enabled)
    };
    let hide_ads_opt = if is_en {
        "Hide ads"
    } else {
        td_string!(locale, ads_disabled)
    };
    let save_ads_btn = if is_en {
        "Save ad preference"
    } else {
        td_string!(locale, save)
    };
    let privacy_link = if is_en {
        "Privacy policy"
    } else {
        td_string!(locale, privacy_policy_title)
    };
    let return_classic = td_string!(locale, labs_topcoat_return);
    let dalamud_heading = if is_en {
        "Dalamud plugin"
    } else {
        td_string!(locale, labs_dalamud)
    };
    let dalamud_help = if is_en {
        "Show plugin setup links when available. Device pairing is a separate step."
    } else {
        td_string!(locale, labs_dalamud_description)
    };
    let plugin_tools_label = if is_en {
        "Plugin tools"
    } else {
        td_string!(locale, plugin_nav)
    };
    let off_label = td_string!(locale, toolbar_pill_off);
    let on_label = td_string!(locale, toolbar_pill_on);
    let save_plugin_btn = if is_en {
        "Save plugin setting"
    } else {
        td_string!(locale, save)
    };
    let setup_dalamud_link = if is_en {
        "Set up Dalamud →".to_owned()
    } else {
        format!("{} →", td_string!(locale, labs_dalamud_setup))
    };
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-preferences" data-setup=(welcome.to_string())>
            <div class="tc-title">
                <div><small>(browser_eyebrow)</small><h1>(title)</h1></div>
                if !welcome {<a href=(site.query.nav("/profile"))>(account_link_label)</a>}
            </div>
            if welcome{
                <p>(welcome_intro)</p>
            }else{
                <nav class="tc-tabs" aria-label=(settings_aria)>
                    <a href="#worlds">(tab_market)</a><a href="#appearance">(tab_appearance)</a>
                    <a href="#levels">(tab_crafters)</a><a href="#ads">(tab_ads)</a><a href="#labs">(tab_labs)</a>
                </nav>
            }
            <form id="worlds" class="tc-preference" action=(SAVE) method="post">
                <input type="hidden" name="section" value=(section)>
                <div class="tc-title">
                    <h2>(market_lang_heading)</h2>
                    if saved=="worlds"{ <span role="status">(saved_badge)</span> }
                </div>
                <div class="tc-controls">
                    market_fields(state:site.state,home:home,region:region,welcome:welcome,locale:locale)
                    language_select(locale:locale)
                </div>
                <p>(market_help)</p>
                <p id="tc-locale-hint">(locale_hint)</p>
                <div class="tc-controls">
                    <button type="submit">(market_submit)</button>
                    if welcome { <a href=(site.query.nav("/"))>(skip_label)</a> } else { <a href=(site.query.nav("/items"))>(explore_link)</a> }
                </div>
            </form>
            if !welcome {
                <form id="appearance" class="tc-preference" action=(SAVE) method="post">
                    <input type="hidden" name="section" value="appearance">
                    (site.query.lang_field())
                    <div class="tc-title">
                        <h2>(tab_appearance)</h2>
                        if saved=="appearance"{<span role="status">(saved_badge)</span>}
                    </div>
                    <fieldset class="tc-theme-modes">
                        <legend>(mode_legend)</legend>
                        for (key,label) in localized_modes {
                            <label><input type="radio" name="mode" value=(key) checked=(mode.as_str()==key)>(label)</label>
                        }
                    </fieldset>
                    <fieldset class="tc-theme-grid">
                        <legend>(palette_legend)</legend>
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
                    <div class="tc-controls"><button type="submit">(save_appearance_btn)</button></div>
                </form>
                <form id="levels" class="tc-preference" action=(SAVE) method="post">
                    <input type="hidden" name="section" value="levels">
                    (site.query.lang_field())
                    <div class="tc-title"><h2>(crafter_heading)</h2>
                        if saved=="levels"{<span role="status">(saved_badge)</span>}
                    </div>
                    <p>(crafter_help)</p>
                    <div class="tc-controls">
                        for (key,label,n) in crafters {
                            <label>(label)<input required="required" type="number" min="0" max="100" name=(key) value=(n.clamp(0,100))></label>
                        }
                    </div>
                    <div class="tc-controls">
                        <button type="submit">(save_levels_btn)</button>
                        <a href=(site.query.nav("/recipe-analyzer"))>(recipe_analyzer_link)</a>
                    </div>
                </form>
                <form id="ads" class="tc-preference" action=(SAVE) method="post">
                    <input type="hidden" name="section" value="ads">
                    (site.query.lang_field())
                    <div class="tc-title"><h2>(ads_heading)</h2>
                        if saved=="ads"{<span role="status">(saved_badge)</span>}
                    </div>
                    <p>(ads_help)</p>
                    <div class="tc-controls">
                        <label>(ads_pref_label)
                            <select name="hidden"><option value="false" selected=(!hidden)>(show_ads_opt)</option><option value="true" selected=(hidden)>(hide_ads_opt)</option></select>
                        </label>
                        <button type="submit">(save_ads_btn)</button><a href=(site.query.nav("/privacy"))>(privacy_link)</a>
                    </div>
                </form>
                <div class="tc-preference" id="labs" tabindex="-1">
                    <div class="tc-title"><h2>(tab_labs)</h2>
                        if saved=="plugin"{<span role="status">(saved_badge)</span>}
                    </div>
                    <form action=(SAVE) method="post" data-testid="market-beta-setting" class="market-beta-setting">
                        <input type="hidden" name="section" value="classic">
                        (site.query.lang_field())
                        <div class="market-beta-header">
                            <h3 id="market-beta-title">"Topcoat beta"</h3>
                            <button type="submit" class="market-beta-switch" role="switch" aria-checked="true"
                                aria-labelledby="market-beta-title" aria-describedby="market-beta-action market-beta-help">
                                <span class="market-beta-track" aria-hidden="true"></span>
                                <span id="market-beta-action">(return_classic)</span>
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
                        (site.query.lang_field())
                        <h3>(dalamud_heading)</h3>
                        <p>(dalamud_help)</p>
                        <div class="tc-controls">
                            <label>(plugin_tools_label)<select name="enabled">
                                <option value="false" selected=(!labs)>(off_label)</option><option value="true" selected=(labs)>(on_label)</option>
                            </select></label>
                            <button type="submit">(save_plugin_btn)</button>
                            if plugin {<a href="/plugin">(setup_dalamud_link)</a>}
                        </div>
                    </form>
                </div>
            }
        </section>
    }.single().await.ok()?.render(cx);
    let page_desc = if is_en {
        "Set your preferred Ultros market, language, appearance and crafting levels."
    } else if welcome {
        td_string!(locale, welcome_page_desc)
    } else {
        td_string!(locale, settings_tool_summary)
    };
    Some(site.page(title.into(), page_desc.into(), content))
}

#[component]
async fn market_fields(
    cx: &Cx,
    state: &WebState,
    home: &str,
    region: &str,
    welcome: bool,
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let home_label = if is_en {
        "Home world"
    } else {
        td_string!(locale, home_world)
    };
    let home_empty = if welcome {
        td_string!(locale, a11y_choose_world)
    } else if is_en {
        "Not set"
    } else {
        td_string!(locale, none)
    };
    let zone_label = td_string!(locale, region_menu_label);
    let zone_empty = if is_en {
        "Automatic"
    } else {
        td_string!(locale, grid_filter_any)
    };
    let home_options = super::discovery::world_options_html(&state.world_helper, home);
    let zone_options = super::discovery::market_options_html(&state.world_helper, region, false);
    Ok(view! {
        <label>(home_label)
            <select name="home" data-value=(home) data-place="true" required=(welcome)>
                <option value="">(home_empty)</option>
                (::topcoat::view::Unescaped::new_unchecked(home_options))
            </select>
        </label>
        <label>(zone_label)
            <select name="zone" data-value=(region) data-place="true">
                <option value="">(zone_empty)</option>
                (::topcoat::view::Unescaped::new_unchecked(zone_options))
            </select>
        </label>
    })
}

#[component]
pub(super) async fn defaults_in(
    cx: &Cx,
    locale: Locale,
    viewer: String,
) -> ::topcoat::Result<impl View> {
    let opened = signal(cx, || false);
    let is_en = locale == Locale::en;
    let heading = if is_en {
        "Market defaults"
    } else {
        td_string!(locale, home_world)
    };
    let close_label = if is_en {
        "Close"
    } else {
        td_string!(locale, grid_close)
    };
    let all_settings = if is_en {
        "All settings →".to_owned()
    } else {
        format!("{} →", td_string!(locale, settings))
    };
    Ok(HoistView::new(view! {
        <dialog id="tc-worlds" aria-labelledby="tc-world-heading" @toggle=$(|_e| { if !opened.get() { opened.set(true); } })>
            <div class="tc-title"><h2 id="tc-world-heading">(heading)</h2>
                <form method="dialog"><button>(close_label)</button></form>
            </div>
            market_defaults(open:$(opened.get()),viewer:viewer)
            <a href="/settings">(all_settings)</a>
        </dialog>
    }))
}

fn character_owner(authenticated: Option<u64>, viewer: &str) -> Option<i64> {
    authenticated
        .filter(|id| id.to_string() == viewer)
        .map(|id| id as i64)
}

async fn character_roster(state: &WebState, owner: i64) -> Vec<(String, i32)> {
    let (claimed, registered) = tokio::join!(
        state.db.get_all_characters_for_discord_user(owner),
        state.db.registered_game_characters(owner),
    );
    // The two rosters use unrelated IDs. Either one can still work alone.
    let claimed = claimed
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, c)| c)
        .map(|c| (format!("{} {}", c.first_name, c.last_name), c.world_id));
    let registered = registered
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.name, c.home_world));
    claimed.chain(registered).collect()
}

#[component]
async fn character_shortcuts(
    cx: &Cx,
    locale: Locale,
    home: &str,
    worlds: &WorldHelper,
    characters: Vec<(String, i32)>,
) -> ::topcoat::Result<impl View> {
    let mut characters = characters;
    characters.sort_unstable();
    characters.dedup();
    let choices = characters
        .into_iter()
        .filter_map(|(name, id)| {
            let world = worlds.lookup_selector(AnySelector::World(id))?.as_world()?;
            Some((name, world.name.as_str()))
        })
        .collect::<Vec<_>>();
    let heading = if locale == Locale::en {
        "Use a character’s home world"
    } else {
        td_string!(locale, set_home_world)
    };
    Ok(view! {
        if !choices.is_empty() {
            <div class="tc-title">
                <h3 id="tc-character-heading">(heading)</h3>
                <a href="/profile">(td_string!(locale, characters))</a>
            </div>
            <div class="tc-links" role="group" aria-labelledby="tc-character-heading">
                for (name, world) in choices {
                    <button class="tc-view-button" type="submit" form="tc-world-form" name="character-home" value=(world) aria-pressed=((world == home).to_string())>
                        if world == home { <span aria-hidden="true">"✓ "</span> }
                        (name)" · "(world)
                    </button>
                }
            </div>
        }
    })
}

fn market_values(hdrs: &HeaderMap, worlds: &WorldHelper) -> (String, String) {
    let read = |key| cookie(hdrs, key).and_then(|name| worlds.lookup_world_by_name(&name));
    let home = read("HOME_WORLD")
        .and_then(|scope| scope.as_world())
        .map(|world| world.name.clone())
        .unwrap_or_default();
    let zone = read("PRICE_ZONE")
        .map(|scope| scope.get_name().to_owned())
        .unwrap_or_default();
    (home, zone)
}

#[shard("/market-beta/market-defaults")]
pub(super) async fn market_defaults(
    cx: &Cx,
    open: bool,
    viewer: String,
) -> ::topcoat::Result<impl View> {
    // Read defaults from this request. No market or cookie data is trusted
    // from the caller, and a closed dialog costs no directory lookup.
    let fields = if open {
        let locale = shard_locale(cx);
        let state = context::<WebState>(cx);
        let (home, zone) = market_values(headers(cx), &state.world_helper);
        let characters = match character_owner(*context::<Option<u64>>(cx), &viewer) {
            Some(owner) => character_roster(state, owner).await,
            None => Vec::new(),
        };
        Some((locale, state, home, zone, characters))
    } else {
        None
    };
    Ok(view! {
        if let Some((locale, state, home, zone, characters))=fields {
            let is_en = locale == Locale::en;
            let defaults_help = if is_en {
                "Your home world sets the default for analyzers. The price zone controls item and gear prices."
            } else {
                td_string!(locale, settings_tool_context)
            };
            let save_defaults = if is_en {
                "Save defaults"
            } else {
                td_string!(locale, save)
            };
            <p>(defaults_help)</p>
            <form id="tc-world-form" class="tc-controls" action="/settings">
                market_fields(state:state,home:&home,region:&zone,welcome:false,locale:locale)
                <button>(save_defaults)</button>
            </form>
            character_shortcuts(locale:locale,home:&home,worlds:&state.world_helper,characters:characters)
        } else {
            <p role="status">"Loading worlds…"</p>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn closed_market_defaults_need_no_request_or_database() {
        let cx = &Cx::new();
        let html = view! { defaults_in(locale:Locale::en,viewer:"123".to_owned()) }
            .single()
            .await
            .unwrap()
            .render(cx);
        assert!(html.contains("tc-worlds"));
        assert!(!html.contains("character-home"));
    }

    #[test]
    fn character_roster_requires_the_same_signed_in_viewer() {
        assert_eq!(character_owner(None, ""), None);
        assert_eq!(character_owner(None, "123"), None);
        assert_eq!(character_owner(Some(123), ""), None);
        assert_eq!(character_owner(Some(123), "456"), None);
        assert_eq!(character_owner(Some(123), "0123"), None);
        assert_eq!(character_owner(Some(123), "123"), Some(123));
    }

    fn sample_worlds() -> WorldHelper {
        use ultros_api_types::world::{Datacenter, Region, World, WorldData};
        WorldHelper::new(WorldData {
            regions: vec![Region {
                id: 1,
                name: "North-America".into(),
                datacenters: vec![Datacenter {
                    id: 10,
                    region_id: 1,
                    name: "Aether".into(),
                    worlds: [(63, "Gilgamesh"), (79, "Cactuar")]
                        .into_iter()
                        .map(|(id, name)| World {
                            id,
                            datacenter_id: 10,
                            name: name.into(),
                        })
                        .collect(),
                }],
            }],
        })
    }

    #[test]
    fn market_defaults_use_canonical_names_and_only_allow_broader_scopes_for_prices() {
        let worlds = sample_worlds();
        for (saved, home, zone) in [
            ("HOME_WORLD=Aether; PRICE_ZONE=Aether", "", "Aether"),
            (
                "HOME_WORLD=North-America; PRICE_ZONE=gilgamesh",
                "",
                "Gilgamesh",
            ),
            (
                "HOME_WORLD=cactuar; PRICE_ZONE=North-America",
                "Cactuar",
                "North-America",
            ),
        ] {
            let mut hdrs = HeaderMap::new();
            hdrs.insert(header::COOKIE, saved.parse().unwrap());
            assert_eq!(
                market_values(&hdrs, &worlds),
                (home.to_owned(), zone.to_owned())
            );
        }
    }

    #[tokio::test]
    async fn character_shortcuts_deduplicate_by_name_and_world_and_mark_all_at_home() {
        let worlds = sample_worlds();
        let characters = vec![
            ("A Hero".into(), 63),
            ("B <Hero>".into(), 63),
            ("A Hero".into(), 79),
            ("A Hero".into(), 63),
            ("Unknown".into(), 10),
        ];
        let cx = &Cx::new();
        let html = view! {
            character_shortcuts(locale:Locale::en,home:"Gilgamesh",worlds:&worlds,characters:characters)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert_eq!(html.matches(r#"form="tc-world-form""#).count(), 3);
        assert_eq!(html.matches(r#"aria-pressed="true""#).count(), 2);
        assert_eq!(html.matches(r#"aria-pressed="false""#).count(), 1);
        assert_eq!(html.matches("A Hero").count(), 2);
        assert!(html.contains(r#"value="Cactuar""#));
        assert!(html.contains("B &lt;Hero&gt;"));
        assert!(!html.contains("Unknown"));
    }

    #[tokio::test]
    async fn language_select_marks_active_locale_and_crafters_localize() {
        let cx = &Cx::new();
        let en_html = view! { language_select(locale: Locale::en) }
            .single()
            .await
            .unwrap()
            .render(cx);
        let ja_html = view! { language_select(locale: Locale::ja) }
            .single()
            .await
            .unwrap()
            .render(cx);
        assert!(
            en_html.contains(r#"<option value="en" selected"#),
            "{en_html}"
        );
        assert!(
            !en_html.contains(r#"<option value="ja" selected"#),
            "{en_html}"
        );
        assert!(
            ja_html.contains(r#"<option value="ja" selected"#),
            "{ja_html}"
        );
        assert!(
            !ja_html.contains(r#"<option value="en" selected"#),
            "{ja_html}"
        );

        let en_crp = crafter_label(i18n::data_for_locale(Locale::en), 0);
        let ja_crp = crafter_label(i18n::data_for_locale(Locale::ja), 0);
        assert_eq!(en_crp, "Carpenter");
        assert!(!ja_crp.is_empty());
        assert_ne!(ja_crp, en_crp);
    }
}
