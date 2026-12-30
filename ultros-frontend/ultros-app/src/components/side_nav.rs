use crate::components::account_menu::AccountMenu;
use crate::components::app_link::AppLink;
use crate::components::home_world_menu::HomeWorldMenu;
use crate::components::icon::Icon;
use crate::components::notification_inbox::NotificationInbox;
use crate::components::region_menu::RegionMenu;
use crate::global_state::changelog::use_whats_new_indicator;
use crate::global_state::home_world::use_home_world;
use crate::global_state::platform::use_platform_hotkeys;
use crate::global_state::search_overlay::use_search_overlay_state;
use crate::global_state::side_nav::use_side_nav_settings;
use crate::i18n::{t, t_string, use_i18n};
use icondata as i;
use leptos::prelude::*;
use leptos_router::hooks::use_location;

/// Group world-specific links under the same tool. Gil and profile have
/// separate destinations in the sidebar even though they share a prefix.
fn section_of(path: &str) -> &str {
    let path = path.trim_matches('/');
    match path {
        "profile/gil" => "profile/gil",
        _ if path.starts_with("group/invite/") => "groups",
        _ => path.split('/').next().unwrap_or_default(),
    }
}

/// One sidebar entry, highlighted whenever the current page belongs to
/// `section`.
///
/// Deliberately a plain `<a>` rather than `<AppLink>`: the router link it wraps sets
/// `aria-current` by comparing the whole resolved href against the URL, and
/// most of these hrefs carry a world (`/flip-finder/{homeworld}`,
/// `/scrip-sources/{homeworld}`). Viewing a world other than your homeworld — or
/// any sub-route like `/items/category/5` — would then leave the sidebar with
/// nothing highlighted. Matching the first path segment is what "which tool am
/// I in" actually means here. The router intercepts clicks on any same-origin
/// anchor, so navigation stays client-side either way.
#[component]
fn SideNavItem(
    #[prop(into)] href: Signal<String>,
    section: &'static str,
    #[prop(into)] icon: Signal<icondata_core::Icon>,
    /// Renders as one of the two "find an item" rows above the tool list,
    /// visually paired with the Search button that sits beside it.
    #[prop(optional)]
    hero: bool,
    /// When true, a small unread dot appears at the trailing edge of the row.
    ///
    /// The signal must be false during SSR and the first client render — the
    /// dot is added to the DOM by a client `Effect`, not rendered by the
    /// server — or hydration will find a node the server never wrote. See
    /// `use_whats_new_indicator`.
    #[prop(optional, into)]
    badge: Option<Signal<bool>>,
    /// Accessible name for `badge`, read out after the row's label.
    #[prop(optional, into)]
    badge_label: Option<Signal<String>>,
    children: Children,
) -> impl IntoView {
    let location = use_location();
    let current = move || {
        location
            .pathname
            .with(|path| section_of(path) == section)
            .then_some("page")
    };
    let class = if hero {
        "side-nav-item side-nav-item-hero"
    } else {
        "side-nav-item"
    };

    let badge_view = move || {
        badge.is_some_and(|badge| badge.get()).then(|| {
            let label = badge_label.map(|label| label.get()).unwrap_or_default();
            view! {
                <span class="side-nav-badge" aria-hidden="true"></span>
                <span class="sr-only">{label}</span>
            }
        })
    };

    let prefetch = with_context::<crate::workspace::Frame, _>(|frame| {
        frame.browse_sections.contains(&section)
    })
    .unwrap_or(false)
    .then_some("intent");
    view! {
        <a href=move || href.get() class=class aria-current=current
            data-topcoat-link=prefetch>
            <Icon aria_hidden=true icon=icon />
            <span class="side-nav-label">{children()}</span>
            {badge_view}
        </a>
    }
}

/// Persistent left sidebar. Brand at top, sections in the middle,
/// utility links + version hash at the bottom.
///
/// Renders at 240px desktop width via the `side-nav` CSS utility
/// (see `style/tailwind.css`). Collapse + mobile drawer behavior
/// is added in later tasks.
#[component]
pub fn SideNav() -> impl IntoView {
    let i18n = use_i18n();
    let server_only = crate::workspace::server_only();
    let nav = use_side_nav_settings();
    let search_overlay = use_search_overlay_state();
    let apple_hotkeys = use_platform_hotkeys().apple;
    let (homeworld, _set_homeworld) = use_home_world();
    let whats_new = use_whats_new_indicator();
    let plugin_available = ultros_frontend_core::plugin_browser::use_setup_available();
    let (dalamud_labs, _) = crate::global_state::labs::use_dalamud_labs();
    let gil_nav_visible = Resource::new_blocking(
        move || dalamud_labs.get(),
        |labs| async move {
            let signed_in = crate::api::get_login().await.is_ok();
            if !signed_in {
                return false;
            }
            if labs {
                return true;
            }
            crate::api::has_gil_history().await.unwrap_or(false)
        },
    );

    // Build world-aware URLs from the current home world, falling back to
    // the world-less route when none is set.
    let with_world = move |path_with_world: &str, path_no_world: &str| {
        let path_with_world = path_with_world.to_string();
        let path_no_world = path_no_world.to_string();
        Signal::derive(move || match homeworld.get() {
            Some(w) => {
                path_with_world.replace("{world}", &leptos_router::location::Url::escape(&w.name))
            }
            None => path_no_world.clone(),
        })
    };

    let git_hash = env!("GIT_HASH");

    view! {
        <aside class="side-nav" aria-label=t_string!(i18n, side_nav_aria_primary)
            id=server_only.then_some("tc-site-nav")
            tabindex=server_only.then_some("-1")>
            <div class="side-nav-brand">
                <AppLink href="/" attr:class="side-nav-brand-link" attr:aria-label=move || format!("Ultros {}", t_string!(i18n, home))>
                    <Icon aria_hidden=true icon=i::MdiJellyfish width="1.6em" height="1.6em" />
                    <span class="side-nav-brand-text">"ULTROS"</span>
                </AppLink>
                {server_only.then(|| view! {
                    <a href="#main-content" class="tc-menu-return">"Back to page"</a>
                })}
                <button
                    class="side-nav-collapse hidden lg:inline-flex"
                    aria-label=t_string!(i18n, side_nav_toggle_sidebar).to_string()
                    aria-pressed=move || if nav.collapsed.get() { "true" } else { "false" }
                    on:click=move |_| nav.collapsed.update(|v| *v = !*v)
                >
                    <Icon aria_hidden=true icon=i::BiChevronLeftSolid />
                </button>
            </div>

            <nav class="side-nav-sections">
                // Search and Item Explorer are the two "find me an item"
                // surfaces — Search jumps to a known item, Explorer browses
                // when you don't know what you want — so they pair above the
                // rule, leaving Tools an honest list of nine analyzers.
                <button
                    class="side-nav-item side-nav-item-hero"
                    aria-keyshortcuts="Control+k Meta+k"
                    on:click=move |_| search_overlay.toggle()
                >
                    <Icon aria_hidden=true icon=i::AiSearchOutlined />
                    <span class="side-nav-label">{t!(i18n, search)}</span>
                    <span class="side-nav-kbd" aria-hidden="true">
                        {move || {
                            if apple_hotkeys.get() {
                                "⌘K".to_string()
                            } else {
                                t_string!(i18n, hotkey_ctrl_k).to_string()
                            }
                        }}
                    </span>
                </button>
                <SideNavItem href="/items".to_string() section="items" icon=i::FaCompassSolid hero=true>
                    {t!(i18n, item_explorer)}
                </SideNavItem>

                <div class="side-nav-rule"></div>

                <SideNavItem href="/".to_string() section="" icon=i::AiHomeFilled>
                    {t!(i18n, home)}
                </SideNavItem>

                <div class="side-nav-section-header">{t!(i18n, side_nav_tools)}</div>

                <SideNavItem
                    href=with_world("/flip-finder/{world}", "/flip-finder")
                    section="flip-finder"
                    icon=i::FaMoneyBillTrendUpSolid
                >
                    {t!(i18n, flip_finder)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/vendor-resale/{world}", "/vendor-resale")
                    section="vendor-resale"
                    icon=i::FaShopSolid
                >
                    {t!(i18n, vendor_resale)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/vendor-sell/{world}", "/vendor-sell")
                    section="vendor-sell"
                    icon=i::FaCashRegisterSolid
                >
                    {t!(i18n, vendor_sell)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/recipe-analyzer/{world}", "/recipe-analyzer")
                    section="recipe-analyzer"
                    icon=i::FaHammerSolid
                >
                    {t!(i18n, recipe_analyzer)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/fc-crafting-analyzer/{world}", "/fc-crafting-analyzer")
                    section="fc-crafting-analyzer"
                    icon=i::MdiSubmarine
                >
                    {t!(i18n, fc_crafting)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/leve-analyzer/{world}", "/leve-analyzer")
                    section="leve-analyzer"
                    icon=i::FaScrollSolid
                >
                    {t!(i18n, leve_analyzer)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/trends/{world}", "/trends")
                    section="trends"
                    icon=i::FaChartLineSolid
                >
                    {t!(i18n, market_trends)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/scrip-sources/{world}", "/scrip-sources")
                    section="scrip-sources"
                    icon=i::FaCoinsSolid
                >
                    {t!(i18n, scrip_sources)}
                </SideNavItem>
                <SideNavItem
                    href=with_world("/venture-analyzer/{world}", "/venture-analyzer")
                    section="venture-analyzer"
                    icon=i::FaBriefcaseSolid
                >
                    {t!(i18n, venture_analyzer)}
                </SideNavItem>
                <SideNavItem
                    href="/currency-exchange".to_string()
                    section="currency-exchange"
                    icon=i::BsArrowLeftRight
                >
                    {t!(i18n, currency_exchange)}
                </SideNavItem>

                <div class="side-nav-section-header">{t!(i18n, side_nav_saved)}</div>

                <SideNavItem href="/list".to_string() section="list" icon=i::AiOrderedListOutlined>
                    {t!(i18n, lists)}
                </SideNavItem>
                <SideNavItem href="/groups".to_string() section="groups" icon=i::BiGroupSolid>
                    {t!(i18n, groups)}
                </SideNavItem>
                <SideNavItem
                    href="/retainers/listings".to_string()
                    section="retainers"
                    icon=i::FaUserTieSolid
                >
                    {t!(i18n, retainers)}
                </SideNavItem>
                <Suspense fallback=|| ()>
                    <Show when=move || gil_nav_visible.get().unwrap_or(false)>
                        <SideNavItem
                            href="/profile/gil".to_string()
                            section="profile/gil"
                            icon=i::FaCoinsSolid
                        >
                            {t!(i18n, gil_nav)}
                        </SideNavItem>
                    </Show>
                </Suspense>
            </nav>

            // Informational links (Discord bot, help, changelog) live in the
            // bottom cluster rather than the tool list — they're reference
            // material, not somewhere you work. Hidden in the collapsed rail
            // along with the footer (see `.app-shell-collapsed .side-nav-info`);
            // expand the sidebar to reach them.
            <nav class="side-nav-info" aria-label=t_string!(i18n, help_label)>
                <Suspense fallback=|| ()>
                <Show when=move || plugin_available.get()>
                    <SideNavItem href="/plugin".to_string() section="plugin" icon=i::BsController>
                        {t!(i18n, plugin_nav)}
                        <span class="ml-2 text-xs text-[color:var(--color-text-muted)]">{t!(i18n, labs_title)}</span>
                    </SideNavItem>
                </Show>
                </Suspense>
                <SideNavItem href="/bot".to_string() section="bot" icon=i::BsDiscord>
                    {t!(i18n, discord_bot)}
                </SideNavItem>
                <SideNavItem href="/help".to_string() section="help" icon=i::BsBook>
                    {t!(i18n, help_label)}
                </SideNavItem>
                <SideNavItem
                    href="/changelog".to_string()
                    section="changelog"
                    icon=i::BsMegaphone
                    badge=whats_new
                    badge_label=Signal::derive(move || t_string!(i18n, changelog_whats_new).to_string())
                >
                    {t!(i18n, changelog_label)}
                </SideNavItem>
            </nav>

            {if server_only {
                let active=use_location().pathname.with(|path|section_of(path).to_owned());
                let signed_in = use_context::<crate::BootstrapUser>().is_some_and(|user| user.0.is_some());
                view! {
                    <div class="tc-nav-account">
                        <form method="post" action="/market-beta/preferences" data-testid="leave-market-beta">
                            <input type="hidden" name="section" value="classic" />
                            <input type="hidden" name="lang" value=crate::social_meta::request_locale().map(leptos_i18n::Locale::as_str) />
                            <button class="side-nav-item" type="submit" title="Return to classic Ultros on this browser" aria-label="Leave beta and return to classic Ultros">
                                <Icon aria_hidden=true icon=i::BsArrowLeftCircle /><span class="side-nav-label">"Leave beta"</span>
                            </button>
                        </form>
                        <a class="side-nav-item" aria-current=(active=="alerts").then_some("page") href="/alerts" title="Alerts">
                            <Icon aria_hidden=true icon=i::BsBell /><span class="side-nav-label">"Alerts"</span>
                        </a>
                        <a class="side-nav-item" aria-current=(active=="settings").then_some("page") href="/settings" title="World, language and theme">
                            <Icon aria_hidden=true icon=i::BsGear /><span class="side-nav-label">"Settings"</span>
                        </a>
                        <a class="side-nav-item" aria-current=(signed_in && active=="profile").then_some("page") href=if signed_in { "/profile" } else { "/login" }>
                            <Icon aria_hidden=true icon=i::BsPerson /><span class="side-nav-label">{if signed_in {"Profile"} else {"Sign in with Discord"}}</span>
                        </a>
                    </div>
                }.into_any()
            } else {
                view! {
                    <NotificationInbox />
                    <HomeWorldMenu />
                    <RegionMenu />
                    <AccountMenu />
                }.into_any()
            }}

            // Footer sits BELOW the inbox + home-world + region + account
            // rows — the social links and commit hash are ambient
            // reference, not controls, so they anchor the very bottom
            // (#1235). Collapsed, the 56px sidebar has no room for the
            // Discord + GitHub pair (GitHub was clipped by the right edge)
            // and the version hash is hidden anyway, so the whole footer is
            // hidden at that width — see `.app-shell-collapsed
            // .side-nav-footer`. The inbox, home-world, region and account
            // rows survive collapse as icon-only triggers, and the
            // collapsed account panel's fixed `bottom` still holds because
            // the footer contributes no height there.
            <div class="side-nav-footer">
                <a href=crate::DISCORD_INVITE class="side-nav-icon-link" aria-label="Discord">
                    <Icon aria_hidden=true icon=i::BsDiscord />
                </a>
                <a href="https://github.com/akarras/ultros" class="side-nav-icon-link" aria-label="GitHub">
                    <Icon aria_hidden=true icon=i::IoLogoGithub />
                </a>
                <a
                    href=format!("https://github.com/akarras/ultros/commit/{git_hash}")
                    class="side-nav-version"
                    title=t_string!(i18n, version).to_string()
                >
                    {git_hash}
                </a>
            </div>
        </aside>
    }
    .into_any()
}
