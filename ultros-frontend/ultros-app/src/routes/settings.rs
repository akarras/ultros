use crate::api::{
    claim_character, delete_user, get_characters, search_characters, unclaim_character,
};
use crate::components::meta::{MetaDescription, MetaRobotsNoIndex, MetaTitle};
use crate::components::tool_help::ToolHeader;
use crate::components::{
    ad::*, crafter_settings::CrafterSettings, loading::*, skeleton::BoxSkeleton, toggle::Toggle,
    world_name::*, world_picker::*,
};
use crate::error::AppResult;
use crate::global_state::cookies::Cookies;
use crate::global_state::labs::use_dalamud_labs;

use crate::components::icon::Icon;
use crate::global_state::home_world::{
    get_price_zone, result_to_selector_read, selector_to_setter_signal, use_home_world,
};
use crate::i18n::*;
use leptos::either::{Either, EitherOf3};
use leptos::prelude::*;
use leptos::reactive::wrappers::write::IntoSignalSetter;

use icondata as i;
use log::info;
use ultros_api_types::FfxivCharacter;
use ultros_api_types::world_helper::AnySelector;

#[component]
fn AddCharacterMenu(claim_character: Action<i32, AppResult<FfxivCharacter>>) -> impl IntoView {
    let (is_open, set_is_open) = signal(false);
    let (character_search, set_character_search) = signal("".to_string());
    let search_action = Action::new(move |search: &String| search_characters(search.to_string()));
    let i18n = use_i18n();

    view! {
        <button
            class="px-4 py-2 rounded-lg bg-brand-900/30 hover:bg-brand-800/40
            border border-white/10 hover:border-brand-300/30
            transition-all duration-300 text-gray-200 hover:text-brand-300
            flex items-center gap-2"
            on:click=move |_| set_is_open(!is_open())
        >
            <Icon icon=i::BiPlusRegular />
            {t!(i18n, add_character)}
        </button>

        {move || {
            claim_character
                .value().get()
                .map(|result| {
                    view! {
                        <div class="mt-4 p-4 rounded-xl bg-brand-900/20 border border-white/10 ">
                            {match result {
                                Ok(character) => {
                                    let name = format!(
                                        "{} {}",
                                        character.first_name,
                                        character.last_name,
                                    );
                                    Either::Left(
                                        view! {
                                            <div class="text-green-400">
                                                {t!(i18n, character_claimed, name = name)}
                                            </div>
                                        },
                                    )
                                }
                                Err(e) => {
                                    Either::Right(
                                        view! {
                                            <div class="text-negative">
                                                {t!(i18n, claim_error)} {e.to_string()}
                                            </div>
                                        },
                                    )
                                }
                            }}
                        </div>
                    }
                })
        }}

        {move || {
            is_open()
                .then(|| {
                    view! {
                        <div class="mt-4 p-6 rounded-xl bg-brand-900/20 border border-white/10 ">
                            <h3 class="text-xl font-bold text-brand-300 mb-4">
                                <label for="search-character-input">
                                    {t!(i18n, search_character)}
                                </label>
                            </h3>
                            <div class="flex gap-2">
                                <input
                                    id="search-character-input"
                                    class="flex-grow p-2 rounded-lg bg-brand-950/50 border border-white/10
                                    focus:outline-none focus:border-brand-300/30 transition-colors"
                                    placeholder=move || t_string!(i18n, enter_character_name).to_string()
                                    prop:value=character_search
                                    on:input=move |input| set_character_search(
                                        event_target_value(&input),
                                    )
                                />
                                <button
                                    class="px-4 py-2 rounded-lg bg-brand-900/30 hover:bg-brand-800/40
                                    border border-white/10 hover:border-brand-300/30
                                    transition-all duration-300 text-gray-200 hover:text-brand-300"
                                    aria-label=move || t_string!(i18n, search_character).to_string()
                                    on:click=move |_| {
                                        let _ = search_action.dispatch(character_search());
                                    }
                                >
                                    <Icon icon=i::AiSearchOutlined />
                                </button>
                            </div>

                            <div class="mt-4">
                                {search_action.pending()().then(|| view! { <Loading /> })}
                                {search_action
                                    .value().get()
                                    .map(|value| match value {
                                        Ok(characters) => {
                                            Either::Left(
                                                view! {
                                                    <div class="space-y-2">
                                                        <h4 class="text-lg font-medium text-brand-300">
                                                            {t!(i18n, search_results)}
                                                        </h4>
                                                        {if characters.is_empty() {
                                                            Either::Left(
                                                                view! {
                                                                    <div class="text-gray-400 italic">
                                                                        {t!(i18n, no_characters_found)}
                                                                    </div>
                                                                },
                                                            )
                                                        } else {
                                                            Either::Right(
                                                                view! {
                                                                    <div class="space-y-2">
                                                                        {characters
                                                                            .into_iter()
                                                                            .map(|character| {
                                                                                view! {
                                                                                    <div class="flex items-center justify-between p-2 rounded-lg
                                                                                    bg-brand-950/30 border border-white/5">
                                                                                        <div class="flex items-center gap-4">
                                                                                            <span class="text-brand-200">
                                                                                                {character.first_name} " " {character.last_name}
                                                                                            </span>
                                                                                            <span class="text-gray-400">
                                                                                                <WorldName id=AnySelector::World(character.world_id) />
                                                                                            </span>
                                                                                        </div>
                                                                                        <button
                                                                                            class="px-3 py-1 rounded-lg bg-brand-800/30 hover:bg-brand-700/40
                                                                                            border border-white/10 hover:border-brand-300/30
                                                                                            transition-all duration-300 text-gray-200 hover:text-brand-300"
                                                                                            on:click=move |_| {
                                                                                                set_is_open(false);
                                                                                                claim_character.dispatch(character.id);
                                                                                            }
                                                                                        >
                                                                                            {t!(i18n, claim)}
                                                                                        </button>
                                                                                    </div>
                                                                                }
                                                                            })
                                                                            .collect::<Vec<_>>()}
                                                                    </div>
                                                                },
                                                            )
                                                        }}
                                                    </div>
                                                },
                                            )
                                        }
                                        Err(e) => {
                                            Either::Right(
                                                view! {
                                                    <div class="text-negative">
                                                        {t!(i18n, failed_to_load_characters)} {e.to_string()}
                                                    </div>
                                                },
                                            )
                                        }
                                    })}
                            </div>
                        </div>
                    }
                })
        }}
    }
}

#[component]
fn HomeWorldPicker() -> impl IntoView {
    let (homeworld, set_homeworld) = use_home_world();
    let (price_region, set_price_region) = get_price_zone();
    let price_region = result_to_selector_read(price_region);
    let set_price_region = selector_to_setter_signal(set_price_region);
    let i18n = use_i18n();

    view! {
        <div class="panel p-6 rounded-xl">
            <h3 class="text-2xl font-bold text-[color:var(--brand-fg)] mb-4">{t!(i18n, world_settings)}</h3>
            <div class="grid md:grid-cols-3 gap-6">
                <div class="space-y-2">
                    <label for="settings-home-world" class="text-lg text-[color:var(--color-text)]">{t!(i18n, home_world)}</label>
                    <WorldOnlyPicker input_id="settings-home-world".to_string() label=Signal::derive(move || t_string!(i18n, home_world).to_string()) current_world=homeworld set_current_world=set_homeworld />
                    <p class="text-sm text-gray-400">
                        {t!(i18n, home_world_desc)}
                    </p>
                </div>

                <div class="space-y-2">
                    <label for="settings-price-zone" class="text-lg text-[color:var(--color-text)]">{t!(i18n, default_price_zone)}</label>
                    <WorldPicker input_id="settings-price-zone".to_string() label=Signal::derive(move || t_string!(i18n, default_price_zone).to_string()) current_world=price_region set_current_world=set_price_region />
                    <p class="text-sm text-gray-400">
                        {t!(i18n, default_price_zone_desc_1)}
                        <a
                            href="/items"
                            class="text-[color:var(--brand-fg)] hover:underline transition-colors"
                        >
                            {t!(i18n, items)}
                        </a> {t!(i18n, default_price_zone_desc_2)}
                    </p>
                </div>
            </div>
        </div>
    }
    .into_any()
}

#[component]
fn AdChoice() -> impl IntoView {
    let ad_choice = use_context::<Cookies>().unwrap();
    let (cookie, set_cookie) = ad_choice.use_cookie_typed::<_, bool>("HIDE_ADS");
    let i18n = use_i18n();
    // The ad badge links here as `/settings#ad-settings`. A full page load
    // jumps to the anchor natively, but a client-side navigation does not,
    // so scroll once the section has mounted. Effects never run during SSR.
    let section = NodeRef::<leptos::html::Section>::new();
    Effect::new(move |_| {
        let Some(el) = section.get() else {
            return;
        };
        if window().location().hash().ok().as_deref() == Some("#ad-settings") {
            el.scroll_into_view();
        }
    });

    view! {
        <section id="ad-settings" node_ref=section class="panel p-6 rounded-xl scroll-mt-4">
            <h3 class="text-2xl font-bold text-[color:var(--brand-fg)] mb-4">{t!(i18n, ad_settings)}</h3>
            <div class="grid md:grid-cols-3 gap-6">
                <div class="col-span-2 space-y-2">
                    <p class="text-[color:var(--color-text)]">
                        {t!(i18n, ad_settings_desc_1)}
                    </p>
                    <p class="text-sm italic text-[color:var(--color-text)]">
                        {t!(i18n, ad_settings_desc_2)}
                    </p>
                </div>

                <div>
                    <Toggle
                        checked=Signal::derive(move || {
                            let cookie = cookie();
                            info!("{cookie:?}");
                            cookie.unwrap_or_default()
                        })
                        set_checked=(move |checked: bool| set_cookie(checked.then_some(true)))
                            .into_signal_setter()
                        checked_label=t_string!(i18n, ads_disabled)
                        unchecked_label=t_string!(i18n, ads_enabled)
                    />
                </div>
            </div>

            <div class="mt-6 flex justify-center">
                <Ad
                    class="ad-banner-ins"
                    ad_slot=slots::SETTINGS_PREVIEW
                    placement="settings_preview"
                    format="horizontal"
                    full_width_responsive=true
                    lazy=true
                />
            </div>
        </section>
    }.into_any()
}

#[component]
fn DeleteUser() -> impl IntoView {
    use crate::error::AppError;
    use ultros_api_types::result::ApiError;

    // Bind the confirmation to the account this document displays. Looking
    // up the session on click could silently switch the target to another tab's user.
    let Some(viewer) = use_context::<crate::BootstrapUser>().and_then(|user| user.0) else {
        return ().into_any();
    };
    let viewer_id = viewer.id;
    let (confirmed, set_confirmed) = signal(false);
    let delete = Action::new(move |_: &()| async move {
        let result = delete_user(viewer_id).await;
        #[cfg(not(feature = "ssr"))]
        if result.is_ok() {
            // Reload to discard account resources and cached private data.
            let _ = window().location().replace("/");
        }
        result
    });
    let pending = delete.pending();
    let changed = Signal::derive(move || {
        matches!(
            delete.value().get(),
            Some(Err(AppError::ApiError(
                ApiError::BadRequest(_) | ApiError::NotAuthenticated
            )))
        )
    });
    let i18n = use_i18n();

    view! {
        <div class="p-6 rounded-xl bg-red-900/20 border border-red-800/30 " data-testid="delete-account">
            <h3 class="text-2xl font-bold text-negative mb-4">{t!(i18n, delete_account)}</h3>
            <p class="mb-2">{t!(i18n, account)}" "<strong>{viewer.username}</strong></p>
            <p class="text-gray-300 mb-4">
                {t!(i18n, delete_account_desc)}
            </p>

            <Show when=move || !changed.get() fallback=move || view! {
                <p role="alert" class="text-negative">
                    {t!(i18n, list_account_changed_title)}" "
                    <a rel="external" class="underline" href="/profile">{t!(i18n, list_account_reload)}</a>
                </p>
            }>
                <div class="space-y-4">
                    <Toggle
                        checked=confirmed
                        set_checked=set_confirmed
                        checked_label=t_string!(i18n, delete_account_confirm)
                        unchecked_label=""
                    />

                    <button
                        class=move || {
                            if confirmed() && !pending.get() {
                                "px-4 py-2 rounded-lg bg-red-800 hover:bg-red-700
                                 text-white transition-colors duration-200"
                            } else {
                                "px-4 py-2 rounded-lg bg-gray-700 text-gray-400 cursor-not-allowed"
                            }
                        }
                        type="button"
                        disabled=move || !confirmed() || pending.get()
                        aria-busy=move || pending.get().to_string()
                        on:click=move |_| {
                            if confirmed.get_untracked() && !pending.get_untracked() {
                                delete.dispatch(());
                            }
                        }
                    >
                        {t!(i18n, delete_my_account)}
                    </button>
                    {move || {
                        delete.value().get().and_then(Result::err).map(|_| view! {
                            <p role="alert" class="text-negative">
                                {t!(i18n, delete_account_error)}
                            </p>
                        })
                    }}
                </div>
            </Show>
        </div>
    }
    .into_any()
}

#[cfg(all(test, feature = "ssr"))]
#[test]
fn deletion_confirmation_requires_and_names_the_displayed_account() {
    let _ = any_spawner::Executor::init_futures_executor();
    let render = |user| {
        Owner::new().with(|| {
            provide_context(leptos_i18n::context::init_i18n_context::<Locale>());
            provide_context(crate::BootstrapUser(user));
            view! { <DeleteUser /> }.to_html()
        })
    };
    assert!(!render(None).contains("delete-account"));
    let html = render(Some(ultros_api_types::user::UserData {
        id: 9_007_199_254_740_993,
        username: "DisplayedOwner".into(),
        avatar: String::new(),
    }));
    assert!(html.contains("delete-account"));
    assert!(html.contains("DisplayedOwner"));
    assert!(!html.contains("9007199254740993"));
}

#[component]
fn LanguageSettings() -> impl IntoView {
    use crate::components::language_picker::LanguagePicker;
    let i18n = use_i18n();
    view! {
        <div class="panel p-6 rounded-xl">
            <h3 class="text-2xl font-bold text-[color:var(--brand-fg)] mb-4">{t!(i18n, language)}</h3>
            <div class="grid lg:grid-cols-[minmax(0,18rem)_1fr] gap-6">
                <div class="space-y-2 max-w-prose">
                    <p class="text-[color:var(--color-text)]">
                        {t!(i18n, language_desc)}
                    </p>
                </div>
                <div class="min-w-0">
                    <LanguagePicker />
                </div>
            </div>
        </div>
    }
    .into_any()
}

#[component]
fn LabsSettings() -> impl IntoView {
    use crate::workspace::{MARKET_BETA_EXIT, MARKET_BETA_GAPS, MARKET_BETA_SUMMARY};
    use leptos_i18n::Locale as _;
    let i18n = use_i18n();
    let query = leptos_router::hooks::use_location().query;
    let (dalamud, set_dalamud) = use_dalamud_labs();
    let plugin_available = ultros_frontend_core::plugin_browser::use_setup_available();
    view! {
        <section id="labs" tabindex="-1" class="panel p-6 rounded-xl space-y-4">
            <h2 class="text-2xl font-bold text-[color:var(--brand-fg)]">{t!(i18n, labs_title)}</h2>
            <p>{t!(i18n, labs_intro)}</p>
            {crate::workspace::market_beta().map(|beta|view! {
                <Show when=move || beta.0 || i18n.get_locale() == Locale::en>
                    <form action="/market-beta/preferences" method="post" class="market-beta-setting" data-testid="market-beta-setting">
                        <input type="hidden" name="section" value=if beta.0 {"classic"} else {"topcoat"} />
                        <input type="hidden" name="lang" value=move || query.with(|params| {
                            params.get_str("lang").and_then(crate::social_card::parse_locale)
                                .map(|locale| locale.as_str())
                        }) />
                        <div class="market-beta-header">
                            <h3 id="market-beta-title">"Topcoat beta"</h3>
                            <button type="submit" class="market-beta-switch" role="switch"
                                aria-checked=if beta.0 {"true"} else {"false"}
                                aria-labelledby="market-beta-title" aria-describedby="market-beta-action market-beta-help">
                                <span class="market-beta-track" aria-hidden="true"></span>
                                <span id="market-beta-action">{move || if beta.0 {
                                    t_string!(i18n, labs_topcoat_return).to_string()
                                } else {
                                    "Try Topcoat".to_string()
                                }}</span>
                            </button>
                        </div>
                        <Show when=move || i18n.get_locale() == Locale::en>
                            <p>{MARKET_BETA_SUMMARY}</p>
                            <div class="market-beta-gaps">
                                <h4>"What still opens in classic"</h4>
                                <ul>{MARKET_BETA_GAPS.into_iter().map(|gap|view!{<li>{gap}</li>}).collect_view()}</ul>
                            </div>
                            <p id="market-beta-help">{MARKET_BETA_EXIT}</p>
                        </Show>
                    </form>
                </Show>
            })}
            <div class="space-y-3" data-testid="dalamud-labs-setting">
                <Toggle checked=dalamud set_checked=set_dalamud
                    checked_label=t_string!(i18n, labs_dalamud)
                    unchecked_label=t_string!(i18n, labs_dalamud) />
                <p class="text-sm text-[color:var(--color-text-muted)] max-w-prose">{t!(i18n, labs_dalamud_description)}</p>
                <Suspense fallback=|| ()>
                <Show when=move || plugin_available.get()>
                    <a class="btn-secondary inline-flex" href="/plugin" rel="external">{t!(i18n, labs_dalamud_setup)}</a>
                </Show>
                </Suspense>
            </div>
        </section>
    }
}

#[component]
pub fn Settings() -> impl IntoView {
    use crate::components::theme_picker::ThemePicker;
    let i18n = use_i18n();
    view! {
        <div class="main-content p-2 sm:p-6">
            <MetaTitle title=move || t_string!(i18n, settings_page_title).to_string() />
            <MetaDescription text=move || t_string!(i18n, settings_page_desc).to_string() />
            <MetaRobotsNoIndex />

            <div class="space-y-6">
                {move || view! {
                    <ToolHeader
                        title=t_string!(i18n, settings).to_string()
                        summary=t_string!(i18n, settings_tool_summary).to_string()
                        context=t_string!(i18n, settings_tool_context).to_string()
                    />
                }}
                {crate::workspace::market_beta().map(|beta|view! {
                    <Show when=move || beta.0 || i18n.get_locale() == Locale::en>
                        <a class="market-beta-link" href="#labs">{t!(i18n, labs_title)}" · Topcoat beta ↓"</a>
                    </Show>
                })}
                <LanguageSettings />
                <HomeWorldPicker />
                <CrafterSettings />
                <ThemePicker />
                <LabsSettings />
                <AdChoice />
            </div>
        </div>
    }
    .into_any()
}
#[component]
pub fn Profile() -> impl IntoView {
    let claim_character = Action::new(move |id: &i32| claim_character(*id));
    let unclaim_character = Action::new(move |id: &i32| unclaim_character(*id));
    let i18n = use_i18n();

    let characters = Resource::new(
        move || (unclaim_character.version()(), claim_character.version()()),
        move |_| get_characters(),
    );

    view! {
        <MetaTitle title=move || t_string!(i18n, profile_meta_title).to_string() />
        <MetaRobotsNoIndex />
        <div class="main-content p-2 sm:p-6">
            <div class="space-y-6">
                <div class="flex items-center justify-between">
                    <h1 class="text-3xl font-bold text-brand-300">{t!(i18n, profile_settings)}</h1>
                </div>

                <HomeWorldPicker />
                <crate::routes::gil::ProfileGilSummaryCard />
                <AdChoice />

                // Characters Section
                                <div class="p-6 rounded-xl bg-gradient-to-br from-brand-950/10 to-black/20
                                border border-white/10 ">
                    <div class="flex items-center justify-between mb-6">
                        <h2 class="text-2xl font-bold text-brand-300">{t!(i18n, characters)}</h2>
                        <AddCharacterMenu claim_character />
                    </div>

                    // Character List
                    <Suspense fallback=move || view! { <BoxSkeleton rows=2 /> }>
                        {move || {
                            characters
                                .get()
                                .map(|characters| match characters {
                                    Ok(characters) if characters.is_empty() => {
                                        EitherOf3::A(
                                            view! {
                                                <div class="text-center p-8 text-gray-400">
                                                    {t!(i18n, no_characters_added)}
                                                </div>
                                            },
                                        )
                                    }
                                    Ok(characters) => {
                                        EitherOf3::B(
                                            view! {
                                                <div class="space-y-3">
                                                    {characters
                                                        .into_iter()
                                                        .map(|character| {
                                                            view! {
                                                                <div class="flex items-center justify-between p-4
                                                                rounded-lg bg-brand-950/30 border border-white/5
                                                                group hover:border-white/10 transition-colors">
                                                                    <div class="flex items-center gap-4">
                                                                        <span class="text-brand-200">
                                                                            {character.first_name} " " {character.last_name}
                                                                        </span>
                                                                        <span class="text-gray-400">
                                                                            <WorldName id=AnySelector::World(character.world_id) />
                                                                        </span>
                                                                    </div>
                                                                    <button
                                                                        class="p-2 rounded-lg bg-red-900/0 hover:bg-red-900/30
                                                                        border border-transparent hover:border-red-800/30
                                                                        text-gray-400 hover:text-negative
                                                                        opacity-0 group-hover:opacity-100
                                                                        transition-all duration-200"
                                                                        aria-label=t_string!(i18n, settings_remove_character_aria)
                                                                        on:click=move |_| {
                                                                            let _ = unclaim_character.dispatch(character.id);
                                                                        }
                                                                    >
                                                                        <Icon icon=i::BiTrashSolid />
                                                                    </button>
                                                                </div>
                                                            }
                                                        })
                                                        .collect::<Vec<_>>()}
                                                </div>
                                            },
                                        )
                                    }
                                    Err(e) => {
                                        EitherOf3::C(
                                            view! {
                                                <div class="p-4 rounded-lg bg-red-900/20 border border-red-800/30 text-negative">
                                                    {t!(i18n, unable_to_fetch_characters)} {e.to_string()}
                                                </div>
                                            },
                                        )
                                    }
                                })
                        }}
                    </Suspense>
                </div>

                // Delete Account Section
                <DeleteUser />
            </div>
        </div>
    }.into_any()
}
