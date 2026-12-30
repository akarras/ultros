//! Server-rendered informational pages (`/about`, `/bot`, `/changelog`,
//! `/privacy`, `/cookie-policy`) and the 404 NotFound view.
//!
//! All user-visible copy reuses the shared `ultros_app::i18n` catalogue via
//! `td_string!`, rendered directly into Topcoat views without a Leptos
//! reactive graph.

use super::{Page, Placement, Site, cookie, shell};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use ultros_app::{
    i18n::{Locale, td_string},
    workspace::{DALAMUD_COOKIE, DISCORD_INVITE, setup_available},
};
use ultros_changelog::{CHANGELOG, ChangelogCategory, ChangelogEntry};

macro_rules! label {
    ($locale:expr, $name:ident) => {
        td_string!($locale, $name)
    };
}

fn locale(site: &Site<'_>) -> Locale {
    site.locale
}

fn titled_page(site: &Site<'_>, title: &str, description: &str, content: String) -> Page {
    let mut page = site.page(String::new(), description.into(), content);
    page.title = title.into();
    page
}

pub(super) async fn about(site: &Site<'_>) -> Option<Page> {
    let locale = locale(site);
    let cx = &Cx::new();
    let content = view! { about_view(locale: locale) }
        .single()
        .await
        .ok()?
        .render(cx);
    Some(titled_page(
        site,
        label!(locale, about_ultros_title),
        label!(locale, about_ultros_desc),
        content,
    ))
}

#[component]
async fn about_view(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let stack = [
        (
            "Axum",
            label!(locale, tech_axum_desc),
            "https://github.com/tokio-rs/axum",
        ),
        (
            "Leptos",
            label!(locale, tech_leptos_desc),
            "https://github.com/leptos-rs/leptos",
        ),
        (
            "SeaORM",
            label!(locale, tech_seaorm_desc),
            "https://github.com/SeaQL/sea-orm",
        ),
        (
            "Serenity",
            label!(locale, tech_serenity_desc),
            "https://github.com/serenity-rs/serenity",
        ),
    ];
    Ok(view! {
        <article class="tc-guide" id="tc-about">
            <header class="tc-title">
                <div>
                    <h1>(label!(locale, about_ultros))</h1>
                    <p class="tc-deck">(label!(locale, about_ultros_text))</p>
                </div>
            </header>
            <div class="tc-links">
                <a class="tc-button" href=(DISCORD_INVITE) target="_blank" rel="noopener noreferrer">
                    (label!(locale, join_discord))
                </a>
                <a class="tc-view-button" href="https://github.com/akarras/ultros" target="_blank" rel="noopener noreferrer">
                    (label!(locale, view_on_github))
                </a>
            </div>
            <section>
                <h2>(label!(locale, technology))</h2>
                <p>(label!(locale, technology_text))</p>
                <div class="tc-guide-grid">
                    for (name, desc, link) in stack {
                        <a href=(link) target="_blank" rel="noopener noreferrer">
                            <h3><strong>(name)</strong></h3>
                            <p>(desc)</p>
                        </a>
                    }
                </div>
            </section>
            <section class="tc-group">
                <h2>(label!(locale, credits_acknowledgements))</h2>
                <p>
                    (label!(locale, credits_universalis_1))
                    <a href="https://universalis.app/" target="_blank" rel="noopener noreferrer">
                        (label!(locale, universalis))
                    </a>
                    (label!(locale, credits_universalis_2))
                </p>
                <p>
                    (label!(locale, credits_ffxiv_datamining_1))
                    <a href="https://github.com/xivapi/ffxiv-datamining" target="_blank" rel="noopener noreferrer">
                        (label!(locale, ffxiv_datamining))
                    </a>
                    "."
                </p>
                <p class="tc-dim">(label!(locale, final_fantasy_copyright))</p>
            </section>
        </article>
    })
}

struct BotCommandGroup {
    title: &'static str,
    description: &'static str,
    commands: Vec<(&'static str, &'static str)>,
}

pub(super) async fn bot(site: &Site<'_>) -> Option<Page> {
    let locale = locale(site);
    let cx = &Cx::new();
    let content = view! { bot_view(locale: locale) }
        .single()
        .await
        .ok()?
        .render(cx);
    let mut page = titled_page(
        site,
        label!(locale, bot_meta_title),
        label!(locale, bot_meta_desc),
        content,
    );
    page.placement = Placement::Guide;
    Some(page)
}

#[component]
async fn bot_view(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let groups = [
        BotCommandGroup {
            title: "/ffxiv prices",
            description: label!(locale, bot_cmd_prices_description),
            commands: vec![
                (
                    "/ffxiv prices current item:<name> world:<world>",
                    label!(locale, bot_cmd_prices_current_desc),
                ),
                (
                    "/ffxiv prices history item:<name> world:<world>",
                    label!(locale, bot_cmd_prices_history_desc),
                ),
            ],
        },
        BotCommandGroup {
            title: "/ffxiv retainer",
            description: label!(locale, bot_cmd_retainer_description),
            commands: vec![
                (
                    "/ffxiv retainer list",
                    label!(locale, bot_cmd_retainer_list_desc),
                ),
                (
                    "/ffxiv retainer add [retainer:<name>] [world] [character]",
                    label!(locale, bot_cmd_retainer_add_desc),
                ),
                (
                    "/ffxiv retainer remove owned_retainer_id:<name>",
                    label!(locale, bot_cmd_retainer_remove_desc),
                ),
                (
                    "/ffxiv retainer check_listings",
                    label!(locale, bot_cmd_retainer_check_listings_desc),
                ),
                (
                    "/ffxiv retainer check_undercuts",
                    label!(locale, bot_cmd_retainer_check_undercuts_desc),
                ),
                (
                    "/ffxiv retainer add_undercut_alert margin_percent:<0-200>",
                    label!(locale, bot_cmd_retainer_add_undercut_alert_desc),
                ),
                (
                    "/ffxiv retainer remove_undercut_alert",
                    label!(locale, bot_cmd_retainer_remove_undercut_alert_desc),
                ),
                (
                    "/ffxiv retainer add_sale_alert",
                    label!(locale, bot_cmd_retainer_add_sale_alert_desc),
                ),
                (
                    "/ffxiv retainer remove_sale_alert",
                    label!(locale, bot_cmd_retainer_remove_sale_alert_desc),
                ),
            ],
        },
        BotCommandGroup {
            title: "/ffxiv list",
            description: label!(locale, bot_cmd_list_description),
            commands: vec![
                (
                    "/ffxiv list show_lists",
                    label!(locale, bot_cmd_list_show_lists_desc),
                ),
                (
                    "/ffxiv list create list_name:<name> region_datacenter_or_world:<scope>",
                    label!(locale, bot_cmd_list_create_desc),
                ),
                (
                    "/ffxiv list remove list_name:<name>",
                    label!(locale, bot_cmd_list_remove_desc),
                ),
                (
                    "/ffxiv list add_item list_name:<name> item_name:<item> [quantity] [hq]",
                    label!(locale, bot_cmd_list_add_item_desc),
                ),
                (
                    "/ffxiv list remove_item list_name:<name> item_name:<item>",
                    label!(locale, bot_cmd_list_remove_item_desc),
                ),
                (
                    "/ffxiv list show_list list_name:<name>",
                    label!(locale, bot_cmd_list_show_list_desc),
                ),
            ],
        },
        BotCommandGroup {
            title: "/ffxiv analyze",
            description: label!(locale, bot_cmd_analyze_description),
            commands: vec![(
                "/ffxiv analyze profit world:<name> [minimum_profit=10000] [number_recently_sold=5] [threshold_days=7]",
                label!(locale, bot_cmd_analyze_profit_desc),
            )],
        },
        BotCommandGroup {
            title: "/ffxiv character",
            description: label!(locale, bot_cmd_character_description),
            commands: vec![(
                "/ffxiv character register name:<First Last> [home_world]",
                label!(locale, bot_cmd_character_register_desc),
            )],
        },
    ];
    Ok(view! {
        <article class="tc-guide" id="tc-bot">
            <header class="tc-title">
                <div>
                    <h1>(label!(locale, bot_heading))</h1>
                    <p class="tc-deck">(label!(locale, bot_tagline))</p>
                </div>
            </header>
            <section id="invite" class="tc-group">
                <h2>(label!(locale, bot_section_invite_heading))</h2>
                <p>
                    (label!(locale, bot_invite_prefix))
                    <code>(label!(locale, bot_permission_use_app_commands))</code>
                    (label!(locale, bot_invite_suffix))
                </p>
                <div class="tc-links">
                    <a class="tc-button" rel="external" href="/invitebot">
                        (label!(locale, bot_invite_button))
                    </a>
                </div>
            </section>
            <section id="getting-started" class="tc-group">
                <h2>(label!(locale, bot_section_getting_started_heading))</h2>
                <p>(label!(locale, bot_setup_step_add_character))</p>
                <ol class="list-decimal list-inside space-y-2">
                    <li>
                        (label!(locale, bot_setup_step_discord_run_prefix))
                        <code class="break-words">"/ffxiv retainer add"</code>
                        (label!(locale, bot_setup_step_discord_run_suffix))
                    </li>
                    <li>
                        (label!(locale, bot_setup_step_run_in_channel_prefix))
                        <code class="break-words">"/ffxiv retainer add_undercut_alert margin_percent:0"</code>
                        (label!(locale, bot_setup_step_run_in_channel_suffix))
                    </li>
                </ol>
            </section>
            <section id="commands">
                <div class="tc-title">
                    <h2>(label!(locale, bot_section_commands_heading))</h2>
                </div>
                for group in groups {
                    <section class="tc-group">
                        <h3><strong>(group.title)</strong></h3>
                        <p class="tc-dim">(group.description)</p>
                        <ul>
                            for (sig, desc) in group.commands {
                                <li>
                                    <div><code class="break-words">(sig)</code></div>
                                    <p class="tc-dim">(desc)</p>
                                </li>
                            }
                        </ul>
                    </section>
                }
            </section>
        </article>
    })
}

struct ChangelogDay<'a> {
    date: &'a str,
    sections: Vec<(ChangelogCategory, Vec<&'a ChangelogEntry>)>,
}

/// Group the flat, server-sorted list into days, preserving the importance
/// ordering `CHANGELOG` already applied within each day and category.
fn changelog_by_day(
    entries: &[ChangelogEntry],
    dalamud_labs: bool,
) -> Vec<(&str, Vec<&ChangelogEntry>)> {
    let mut days: Vec<(&str, Vec<&ChangelogEntry>)> = Vec::new();
    for entry in entries {
        if entry.labs
            && entry
                .link
                .as_deref()
                .is_some_and(crate::web::plugin::browser::is_page)
            && !dalamud_labs
        {
            continue;
        }
        match days.last_mut() {
            Some((date, day_entries)) if *date == entry.date.as_ref() => day_entries.push(entry),
            _ => days.push((entry.date.as_ref(), vec![entry])),
        }
    }
    days
}

fn changelog_days(entries: &[ChangelogEntry], dalamud_labs: bool) -> Vec<ChangelogDay<'_>> {
    changelog_by_day(entries, dalamud_labs)
        .into_iter()
        .map(|(date, day_entries)| {
            let sections = ChangelogCategory::ALL
                .into_iter()
                .filter_map(|category| {
                    let items: Vec<_> = day_entries
                        .iter()
                        .copied()
                        .filter(|entry| entry.category == category)
                        .collect();
                    (!items.is_empty()).then_some((category, items))
                })
                .collect();
            ChangelogDay { date, sections }
        })
        .collect()
}

fn changelog_category_label(locale: Locale, category: ChangelogCategory) -> &'static str {
    match category {
        ChangelogCategory::Features => label!(locale, changelog_features),
        ChangelogCategory::Improvements => label!(locale, changelog_improvements),
        ChangelogCategory::BugFixes => label!(locale, changelog_bug_fixes),
    }
}

pub(super) async fn changelog(site: &Site<'_>) -> Option<Page> {
    let locale = locale(site);
    let labs = cookie(site.headers, DALAMUD_COOKIE).as_deref() == Some("true");
    let plugin_available = labs
        && super::plugin::info(site)
            .await
            .as_ref()
            .is_some_and(setup_available);
    let cx = &Cx::new();
    let content = view! {
        changelog_view(entries: CHANGELOG, dalamud_labs: plugin_available, locale: locale, lang: site.query.explicit_lang())
    }
    .single()
    .await
    .ok()?
    .render(cx);
    let mut page = titled_page(
        site,
        label!(locale, changelog_meta_title),
        label!(locale, changelog_meta_desc),
        content,
    );
    page.placement = Placement::Guide;
    Some(page)
}

#[component]
async fn changelog_view(
    cx: &Cx,
    entries: &[ChangelogEntry],
    dalamud_labs: bool,
    locale: Locale,
    lang: Option<Locale>,
) -> ::topcoat::Result<impl View> {
    let days = changelog_days(entries, dalamud_labs);
    Ok(view! {
        <article class="tc-guide" id="tc-changelog">
            <header class="tc-title">
                <div>
                    <h1>(label!(locale, changelog_page_heading))</h1>
                    <p class="tc-deck">(label!(locale, changelog_intro))</p>
                </div>
            </header>
            if !days.is_empty() {
                <ol>
                    for day in days {
                        <li>
                            <h2><time datetime=(day.date)>(day.date)</time></h2>
                            <div class="tc-guide-grid">
                                for (category, category_entries) in day.sections {
                                    <section>
                                        <h3><strong>(changelog_category_label(locale, category))</strong></h3>
                                        <ul>
                                            for entry in category_entries {
                                                <li>
                                                    <h4>
                                                        <strong>(entry.title.as_ref())</strong>
                                                        if entry.labs {
                                                            " "
                                                            <span class="tc-tag" title=(label!(locale, changelog_labs_hint))>
                                                                (label!(locale, labs_title))
                                                            </span>
                                                        }
                                                    </h4>
                                                    <p>(entry.blurb.as_ref())</p>
                                                    if let Some(href) = entry.link.as_deref() {
                                                        <p>
                                                            <a href=(shell::nav_href(href, lang).into_owned())>(label!(locale, changelog_try_it))" →"</a>
                                                        </p>
                                                    }
                                                </li>
                                            }
                                        </ul>
                                    </section>
                                }
                            </div>
                        </li>
                    }
                </ol>
            }
        </article>
    })
}

pub(super) async fn privacy(site: &Site<'_>) -> Option<Page> {
    let locale = locale(site);
    let cx = &Cx::new();
    let content = view! { privacy_view(locale: locale,lang:site.query.explicit_lang()) }
        .single()
        .await
        .ok()?
        .render(cx);
    Some(titled_page(
        site,
        label!(locale, privacy_policy_title),
        label!(locale, privacy_policy_meta_description),
        content,
    ))
}

#[component]
async fn privacy_view(
    cx: &Cx,
    locale: Locale,
    lang: Option<Locale>,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <article class="tc-guide" id="tc-privacy">
            <header class="tc-title">
                <div>
                    <h1>(label!(locale, privacy_policy_title))</h1>
                    <p class="tc-deck">(label!(locale, privacy_policy_last_updated))</p>
                </div>
            </header>
            <p>(label!(locale, privacy_policy_intro))</p>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_auto_heading))</h2>
                <p>(label!(locale, privacy_policy_auto_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_cookies_heading))</h2>
                <p>(label!(locale, privacy_policy_cookies_body))</p>
                <p><a href=(shell::nav_href("/cookie-policy",lang))>(label!(locale, privacy_policy_cookie_link))</a></p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_account_heading))</h2>
                <p>(label!(locale, privacy_policy_account_body))</p>
                <p>(label!(locale, privacy_policy_account_data_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_analytics_heading))</h2>
                <p>(label!(locale, privacy_policy_analytics_body))</p>
                <p>
                    <a href="https://policies.google.com/technologies/partner-sites" rel="noopener">
                        (label!(locale, privacy_policy_google_data_link))
                    </a>
                </p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_ads_heading))</h2>
                <p>(label!(locale, privacy_policy_ads_body))</p>
                <p>
                    <a href="https://adssettings.google.com" rel="noopener">
                        (label!(locale, privacy_policy_ads_settings_link))
                    </a>
                </p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_errors_heading))</h2>
                <p>(label!(locale, privacy_policy_errors_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_market_heading))</h2>
                <p>(label!(locale, privacy_policy_market_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_sharing_heading))</h2>
                <p>(label!(locale, privacy_policy_sharing_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_retention_heading))</h2>
                <p>(label!(locale, privacy_policy_retention_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, privacy_policy_contact_heading))</h2>
                <p>(label!(locale, privacy_policy_contact_body))</p>
                <p>
                    <a href=(DISCORD_INVITE) rel="noopener">
                        (label!(locale, privacy_policy_contact_discord_link))
                    </a>
                </p>
            </section>
        </article>
    })
}

pub(super) async fn cookie_policy(site: &Site<'_>) -> Option<Page> {
    let locale = locale(site);
    let cx = &Cx::new();
    let content = view! { cookie_policy_view(locale: locale) }
        .single()
        .await
        .ok()?
        .render(cx);
    Some(titled_page(
        site,
        label!(locale, cookie_policy_title),
        label!(locale, cookie_policy_meta_description),
        content,
    ))
}

#[component]
async fn cookie_policy_view(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <article class="tc-guide" id="tc-cookie-policy">
            <header class="tc-title">
                <div>
                    <h1>(label!(locale, cookie_policy_title))</h1>
                </div>
            </header>
            <p>
                (label!(locale, cookie_policy_intro))
                <a href="https://ultros.app/cookie-policy">"https://ultros.app/cookie-policy"</a>
            </p>

            <section class="tc-group">
                <h2>(label!(locale, cookie_policy_what_are_cookies))</h2>
                <p>(label!(locale, cookie_policy_what_are_cookies_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, cookie_policy_how_we_use))</h2>
                <p>(label!(locale, cookie_policy_how_we_use_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, cookie_policy_disabling))</h2>
                <p>(label!(locale, cookie_policy_disabling_body))</p>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, cookie_policy_cookies_we_set))</h2>
                <ul class="list-disc pl-6 space-y-2">
                    <li>
                        <p><strong>(label!(locale, cookie_policy_login_cookies_title))</strong></p>
                        <p>(label!(locale, cookie_policy_login_cookies_body))</p>
                    </li>
                    <li>
                        <p><strong>(label!(locale, cookie_policy_preference_cookies_title))</strong></p>
                        <p>(label!(locale, cookie_policy_preference_cookies_body))</p>
                    </li>
                </ul>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, cookie_policy_third_party))</h2>
                <p>(label!(locale, cookie_policy_third_party_body))</p>
                <ul class="list-disc pl-6 space-y-2">
                    <li>
                        <p>(label!(locale, cookie_policy_analytics_body))</p>
                    </li>
                    <li>
                        <p>(label!(locale, cookie_policy_adsense_body))</p>
                        <p>
                            <a href="https://policies.google.com/technologies/ads" rel="noopener">
                                (label!(locale, cookie_policy_adsense_faq))
                            </a>
                        </p>
                    </li>
                </ul>
            </section>

            <section class="tc-group">
                <h2>(label!(locale, cookie_policy_more_info))</h2>
                <p>(label!(locale, cookie_policy_more_info_body))</p>
                <p>(label!(locale, cookie_policy_contact_intro))</p>
                <ul class="list-disc pl-6 space-y-2">
                    <li>
                        <a href=(DISCORD_INVITE) rel="noopener">
                            (label!(locale, cookie_policy_contact_discord))
                        </a>
                    </li>
                    <li>(label!(locale, cookie_policy_contact_email))</li>
                </ul>
            </section>
        </article>
    })
}

pub(super) async fn not_found(site: &Site<'_>) -> Option<Page> {
    let locale = locale(site);
    let cx = &Cx::new();
    let content = view! { not_found_view(locale: locale,lang:site.query.explicit_lang()) }
        .single()
        .await
        .ok()?
        .render(cx);
    let mut page = titled_page(
        site,
        label!(locale, not_found_meta_title),
        label!(locale, not_found_body),
        content,
    );
    page.noindex = true;
    Some(page)
}

#[component]
async fn not_found_view(
    cx: &Cx,
    locale: Locale,
    lang: Option<Locale>,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <section class="tc-blank" id="tc-not-found">
            <span aria-hidden="true">"404"</span>
            <h1>(label!(locale, not_found_heading))</h1>
            <p>(label!(locale, not_found_body))</p>
            <div class="tc-links">
                <a class="tc-button" href=(shell::nav_href("/",lang))>(label!(locale, not_found_return_home))</a>
                <a class="tc-view-button" href=(shell::nav_href("/items",lang))>(label!(locale, item_explorer))</a>
            </div>
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;
    use ultros_changelog::ChangelogImportance;

    fn sample_entry(
        date: &'static str,
        category: ChangelogCategory,
        importance: ChangelogImportance,
        title: &'static str,
    ) -> ChangelogEntry {
        ChangelogEntry {
            date: Cow::Borrowed(date),
            category,
            importance,
            title: Cow::Borrowed(title),
            blurb: Cow::Borrowed("A player-facing change."),
            link: None,
            labs: false,
        }
    }

    #[tokio::test]
    async fn about_view_renders_localized_content_and_links() {
        let cx = &Cx::new();
        let en = view! { about_view(locale: Locale::en) }
            .single()
            .await
            .unwrap()
            .render(cx);
        let ja = view! { about_view(locale: Locale::ja) }
            .single()
            .await
            .unwrap()
            .render(cx);

        for html in [&en, &ja] {
            assert!(html.contains(DISCORD_INVITE));
            assert!(html.contains("https://github.com/akarras/ultros"));
            assert!(html.contains("Axum"));
            assert!(html.contains("Leptos"));
            assert!(html.contains("SeaORM"));
            assert!(html.contains("Serenity"));
            assert!(html.contains("https://universalis.app/"));
            assert!(html.contains("https://github.com/xivapi/ffxiv-datamining"));
        }
        assert!(en.contains(td_string!(Locale::en, about_ultros)));
        assert!(en.contains(td_string!(Locale::en, technology)));
        assert!(en.contains(td_string!(Locale::en, tech_axum_desc)));
        assert!(en.contains(td_string!(Locale::en, final_fantasy_copyright)));
        assert!(ja.contains(td_string!(Locale::ja, about_ultros)));
        assert!(ja.contains(td_string!(Locale::ja, technology)));
        assert!(ja.contains(td_string!(Locale::ja, join_discord)));
        assert_ne!(ja, en);
    }

    #[tokio::test]
    async fn bot_view_renders_localized_guide_and_all_command_groups() {
        let cx = &Cx::new();
        let en = view! { bot_view(locale: Locale::en) }
            .single()
            .await
            .unwrap()
            .render(cx);
        let ja = view! { bot_view(locale: Locale::ja) }
            .single()
            .await
            .unwrap()
            .render(cx);

        for html in [&en, &ja] {
            assert!(html.contains(r#"href="/invitebot""#));
            for group in [
                "/ffxiv prices",
                "/ffxiv retainer",
                "/ffxiv list",
                "/ffxiv analyze",
                "/ffxiv character",
            ] {
                assert!(html.contains(group), "missing command group {group}");
            }
            assert!(html.contains("/ffxiv retainer list"));
            assert!(html.contains("/ffxiv retainer remove_sale_alert"));
            assert!(html.contains("/ffxiv list show_lists"));
            assert!(html.contains("/ffxiv analyze profit"));
            assert!(html.contains("/ffxiv character register"));
        }
        assert!(en.contains(td_string!(Locale::en, bot_heading)));
        assert!(en.contains(td_string!(Locale::en, bot_invite_button)));
        assert!(en.contains(td_string!(Locale::en, bot_cmd_analyze_profit_desc)));
        assert!(ja.contains(td_string!(Locale::ja, bot_heading)));
        assert!(ja.contains(td_string!(Locale::ja, bot_invite_button)));
        assert!(ja.contains(td_string!(Locale::ja, bot_cmd_retainer_list_desc)));
        assert_ne!(ja, en);
    }

    #[test]
    fn changelog_grouping_preserves_order_and_filters_plugin_labs_entries() {
        use ChangelogCategory::*;
        use ChangelogImportance::*;

        assert!(changelog_by_day(&[], false).is_empty());

        let mut plugin = sample_entry("2026-10-25", Features, High, "Game plugin");
        plugin.labs = true;
        plugin.link = Some(Cow::Borrowed("/plugin"));

        let mut non_plugin_labs = sample_entry("2026-10-24", BugFixes, Medium, "Beta fix");
        non_plugin_labs.labs = true;
        non_plugin_labs.link = Some(Cow::Borrowed("/items"));

        let feed = [
            plugin,
            sample_entry("2026-10-24", Features, High, "Newest"),
            non_plugin_labs,
            sample_entry("2026-10-24", Features, Low, "Lower priority feature"),
            sample_entry("2026-10-23", Improvements, Medium, "Older day"),
        ];

        let hidden = changelog_days(&feed, false);
        assert_eq!(hidden.len(), 2);
        assert_eq!(hidden[0].date, "2026-10-24");
        assert_eq!(hidden[0].sections.len(), 2);
        assert_eq!(hidden[0].sections[0].0, Features);
        assert_eq!(hidden[0].sections[0].1.len(), 2);
        assert_eq!(hidden[0].sections[0].1[0].title, "Newest");
        assert_eq!(hidden[0].sections[0].1[1].title, "Lower priority feature");
        assert_eq!(hidden[0].sections[1].0, BugFixes);
        assert_eq!(hidden[1].date, "2026-10-23");

        let visible = changelog_days(&feed, true);
        assert_eq!(visible.len(), 3);
        assert_eq!(visible[0].date, "2026-10-25");
        assert_eq!(visible[0].sections[0].1[0].title, "Game plugin");
    }

    #[tokio::test]
    async fn changelog_view_renders_localized_entries_and_respects_labs_opt_in() {
        use ChangelogCategory::*;
        use ChangelogImportance::*;

        let mut plugin = sample_entry("2026-10-25", Features, High, "Plugin Labs Feature");
        plugin.labs = true;
        plugin.link = Some(Cow::Borrowed("/plugin"));

        let mut public = sample_entry("2026-10-24", Improvements, High, "Public Improvement");
        public.link = Some(Cow::Borrowed("/items"));

        let mut exchange = sample_entry("2026-10-24", Improvements, High, "Currency Exchange");
        exchange.link = Some(Cow::Borrowed("/currency-exchange"));

        let feed = [plugin, public, exchange];
        let feed_slice: &[ChangelogEntry] = &feed;
        let cx = &Cx::new();

        let en_hidden = view! {
            changelog_view(entries: feed_slice, dalamud_labs: false, locale: Locale::en, lang: None)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        let en_visible = view! {
            changelog_view(entries: feed_slice, dalamud_labs: true, locale: Locale::en, lang: None)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        let ja_visible = view! {
            changelog_view(entries: feed_slice, dalamud_labs: true, locale: Locale::ja, lang: Some(Locale::ja))
        }
        .single()
        .await
        .unwrap()
        .render(cx);

        assert!(!en_hidden.contains("Plugin Labs Feature"));
        assert!(en_hidden.contains("Public Improvement"));
        assert!(en_hidden.contains(r#"<time datetime="2026-10-24">2026-10-24</time>"#));
        assert!(en_hidden.contains(r#"href="/items""#));
        assert!(en_hidden.contains(td_string!(Locale::en, changelog_try_it)));

        assert!(en_visible.contains("Plugin Labs Feature"));
        assert!(en_visible.contains(td_string!(Locale::en, labs_title)));
        assert!(en_visible.contains(td_string!(Locale::en, changelog_labs_hint)));
        assert!(en_visible.contains(td_string!(Locale::en, changelog_features)));
        assert!(en_visible.contains(td_string!(Locale::en, changelog_improvements)));

        assert!(ja_visible.contains(td_string!(Locale::ja, changelog_page_heading)));
        assert!(ja_visible.contains(td_string!(Locale::ja, changelog_features)));
        assert!(ja_visible.contains(td_string!(Locale::ja, changelog_try_it)));
        assert!(ja_visible.contains(r#"href="/items?lang=ja""#));
        assert!(ja_visible.contains(r#"href="/currency-exchange?lang=ja""#));
        assert!(ja_visible.contains(r#"href="/plugin""#));
        assert!(ja_visible.contains(td_string!(Locale::ja, labs_title)));
        assert_ne!(ja_visible, en_visible);

        // Compiled history also renders cleanly.
        let compiled = view! {
            changelog_view(entries: CHANGELOG, dalamud_labs: false, locale: Locale::en, lang: None)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        assert!(compiled.contains("<time datetime="));
    }

    #[tokio::test]
    async fn legal_pages_render_localized_sections_and_links() {
        let cx = &Cx::new();

        let en_privacy = view! { privacy_view(locale: Locale::en,lang:None) }
            .single()
            .await
            .unwrap()
            .render(cx);
        let ja_privacy = view! { privacy_view(locale: Locale::ja,lang:Some(Locale::ja)) }
            .single()
            .await
            .unwrap()
            .render(cx);

        assert!(en_privacy.contains(r#"href="/cookie-policy""#));
        assert!(ja_privacy.contains(r#"href="/cookie-policy?lang=ja""#));
        for html in [&en_privacy, &ja_privacy] {
            assert!(html.contains("https://policies.google.com/technologies/partner-sites"));
            assert!(html.contains("https://adssettings.google.com"));
            assert!(html.contains(DISCORD_INVITE));
        }
        assert!(en_privacy.contains(td_string!(Locale::en, privacy_policy_title)));
        assert!(en_privacy.contains(td_string!(Locale::en, privacy_policy_auto_heading)));
        assert!(en_privacy.contains(td_string!(Locale::en, privacy_policy_contact_heading)));
        assert!(ja_privacy.contains(td_string!(Locale::ja, privacy_policy_title)));
        assert!(ja_privacy.contains(td_string!(Locale::ja, privacy_policy_cookies_heading)));
        assert_ne!(ja_privacy, en_privacy);

        let en_cookies = view! { cookie_policy_view(locale: Locale::en) }
            .single()
            .await
            .unwrap()
            .render(cx);
        let ja_cookies = view! { cookie_policy_view(locale: Locale::ja) }
            .single()
            .await
            .unwrap()
            .render(cx);

        for html in [&en_cookies, &ja_cookies] {
            assert!(html.contains("https://ultros.app/cookie-policy"));
            assert!(html.contains("https://policies.google.com/technologies/ads"));
            assert!(html.contains(DISCORD_INVITE));
        }
        assert!(en_cookies.contains(td_string!(Locale::en, cookie_policy_title)));
        assert!(en_cookies.contains(td_string!(Locale::en, cookie_policy_what_are_cookies)));
        assert!(en_cookies.contains(td_string!(Locale::en, cookie_policy_login_cookies_title)));
        assert!(en_cookies.contains(td_string!(Locale::en, cookie_policy_contact_email)));
        assert!(ja_cookies.contains(td_string!(Locale::ja, cookie_policy_title)));
        assert!(ja_cookies.contains(td_string!(Locale::ja, cookie_policy_cookies_we_set)));
        assert!(ja_cookies.contains(td_string!(Locale::ja, cookie_policy_third_party)));
        assert_ne!(ja_cookies, en_cookies);
    }

    #[tokio::test]
    async fn not_found_view_renders_localized_empty_state_and_navigation() {
        let cx = &Cx::new();
        let en = view! { not_found_view(locale: Locale::en,lang:None) }
            .single()
            .await
            .unwrap()
            .render(cx);
        let ja = view! { not_found_view(locale: Locale::ja,lang:Some(Locale::ja)) }
            .single()
            .await
            .unwrap()
            .render(cx);

        for (html, suffix) in [(&en, ""), (&ja, "?lang=ja")] {
            assert!(html.contains("404"));
            assert!(html.contains(&format!(r#"href="/{suffix}""#)));
            assert!(html.contains(&format!(r#"href="/items{suffix}""#)));
        }
        assert!(en.contains(td_string!(Locale::en, not_found_heading)));
        assert!(en.contains(td_string!(Locale::en, not_found_body)));
        assert!(en.contains(td_string!(Locale::en, not_found_return_home)));
        assert!(en.contains(td_string!(Locale::en, item_explorer)));
        assert!(ja.contains(td_string!(Locale::ja, not_found_heading)));
        assert!(ja.contains(td_string!(Locale::ja, not_found_body)));
        assert!(ja.contains(td_string!(Locale::ja, not_found_return_home)));
        assert!(ja.contains(td_string!(Locale::ja, item_explorer)));
        assert_ne!(ja, en);
    }
}
