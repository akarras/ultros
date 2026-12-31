//! Only public setup information and the current user's display name are
//! rendered. Pairing credentials stay in the isolated browser flow.
use super::{Page, Site, UserData, cookie};
use ::topcoat::{
    context::Cx,
    view::{View, ViewExt, component, view},
};
use ultros_api_types::plugin::PluginWebsiteInfo;
use ultros_app::{
    i18n::{Locale, td_string},
    workspace::{DALAMUD_COOKIE, setup_available},
};

// Keep the permission descriptions and setup guidance in the same catalogue
// as classic, rendered directly without a Leptos reactive graph.
macro_rules! label {
    ($locale:expr, $name:ident) => {
        td_string!($locale, $name)
    };
}

/// The isolated API enforces the deployment host even for setup information.
/// Forward that one header to the in-process router without account cookies.
pub(super) async fn info(site: &Site<'_>) -> Option<PluginWebsiteInfo> {
    use axum::http::{HeaderMap, Method, header::HOST};
    let mut headers = HeaderMap::new();
    if let Some(host) = site.headers.get(HOST) {
        headers.insert(HOST, host.clone());
    }
    let (status, bytes) = site
        .api
        .request(Method::GET, "/api/v1/plugin/browser/info", headers, None)
        .await
        .ok()?;
    if !status.is_success() {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(super) async fn render(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let locale = site.locale;
    let guide_path = matches!(site.path, "/plugin" | "/plugin/");
    let verify = site.path == "/plugin/verify";
    let devices = site.path == "/plugin/devices";
    let labs = cookie(site.headers, DALAMUD_COOKIE).as_deref() == Some("true");
    // The game opens these two for someone who already has the plugin, and this
    // browser may never have seen the setting. Labs only decides who is offered it.
    let connection = verify || devices;
    let info = if labs || connection {
        info(site).await
    } else {
        None
    };
    let available = labs && info.as_ref().is_some_and(setup_available);
    let title = match site.path {
        "/plugin" | "/plugin/" => label!(locale, plugin_guide_title),
        "/plugin/verify" => label!(locale, plugin_verify_title),
        "/plugin/devices" => label!(locale, plugin_devices_title),
        _ => label!(locale, plugin_not_found_title),
    };
    let cx = &Cx::new();
    let content = view! {
        <div id="tc-plugin">
            <h1>(if available {label!(locale, plugin_heading)} else {label!(locale, plugin_nav)})</h1>
            if available {
                <nav class="tc-tabs" aria-label=(label!(locale, plugin_nav))>
                    for (path,name,here) in [
                        ("/plugin",label!(locale, plugin_nav_guide),guide_path),
                        ("/plugin/verify",label!(locale, plugin_nav_connect),verify),
                        ("/plugin/devices",label!(locale, plugin_nav_clients),devices)
                    ] {
                        <a href=(path) aria-current=(here.to_string())>(name)</a>
                    }
                </nav>
            }
            if labs || connection {
                <aside class="tc-plugin-note" role="note">
                    <p>(label!(locale, plugin_labs_warning))</p>
                    if let Some(config) = info.as_ref().filter(|c|c.localhost) {
                        <p><strong>(label!(locale, plugin_guide_development))" · "</strong>(td_string!(locale, plugin_local_body, origin = config.origin.as_str()))</p>
                    }
                </aside>
            }
            if !guide_path && !verify && !devices {
                <p>(label!(locale, plugin_not_found_body))" "<a href="/plugin">(label!(locale, plugin_not_found_link))</a></p>
            } else if !labs && !connection {
                <div class="tc-plugin-card" data-testid="plugin-labs-required">
                    <p>(label!(locale, plugin_labs_required))</p>
                    <a href=(site.query.nav("/settings#labs"))>(label!(locale, plugin_labs_settings))" →"</a>
                </div>
            } else if guide_path {
                if let Some(config) = info.as_ref() {
                    if available {
                        guide(config: config, user: user, locale: locale)
                    } else {
                        <p role="status" data-testid="plugin-unavailable">(label!(locale, plugin_guide_unavailable))</p>
                        <a href=(site.query.nav("/"))>(label!(locale, home))</a>
                    }
                } else {
                    <p role="status">(label!(locale, plugin_guide_retry))</p>
                }
            } else {
                <section class="tc-plugin-card">
                    <h2>(if verify {label!(locale, plugin_verify_heading)} else {label!(locale, plugin_devices_heading)})</h2>
                    if devices { <p>(label!(locale, plugin_devices_intro))</p> }
                    if !info.as_ref().is_some_and(|config|config.enabled) {
                        <p>(label!(locale, plugin_connections_unavailable))</p>
                    } else if devices && user.is_none() {
                        sign_in(next: "/plugin/devices", locale: locale)
                    } else {
                        <div data-plugin-controls=(if devices {"devices"} else if user.is_some() {"verify"} else {"signin"})>
                            <p role="status" id="tc-plugin-status">(label!(locale, plugin_preparing_connection))</p>
                            <p role="alert" id="tc-plugin-error"></p>
                            <noscript><p>(label!(locale, plugin_needs_javascript))</p></noscript>
                            if user.is_none() {
                                <template id="tc-plugin-signin">
                                    <div data-testid="plugin-link-ready">
                                        sign_in(next: "/plugin/verify", locale: locale)
                                    </div>
                                </template>
                            } else {
                                permissions(verify: verify, locale: locale)
                                if verify { verification(locale: locale) } else { clients(available: available, locale: locale) }
                            }
                            <a href=(site.path) id="tc-plugin-retry" hidden="hidden">(label!(locale, plugin_start_again))</a>
                        </div>
                    }
                </section>
                if verify {
                    <p>(label!(locale, plugin_need_install))" "<a href="/plugin">(label!(locale, plugin_follow_setup_guide))</a></p>
                }
            }
        </div>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        String::new(),
        label!(locale, plugin_guide_prices_body).into(),
        content,
    );
    page.title = title.into();
    page.noindex = true;
    page.styles = &["plugin"];
    Some(page)
}

#[component]
async fn sign_in(cx: &Cx, next: &'static str, locale: Locale) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <p>(label!(locale, plugin_signin_intro))</p>
        <a href=(format!("/login?next={next}")) rel="external">(label!(locale, plugin_signin_button))" →"</a>
    })
}

#[component]
async fn guide(
    cx: &Cx,
    config: &PluginWebsiteInfo,
    user: Option<&UserData>,
    locale: Locale,
) -> ::topcoat::Result<impl View> {
    let features = [
        (
            label!(locale, plugin_guide_prices),
            label!(locale, plugin_guide_prices_body),
        ),
        (
            label!(locale, plugin_guide_lists),
            label!(locale, plugin_guide_lists_body),
        ),
        (
            label!(locale, plugin_guide_retainers),
            label!(locale, plugin_guide_retainers_body),
        ),
        (
            label!(locale, plugin_guide_alerts),
            label!(locale, plugin_guide_alerts_body),
        ),
    ];
    let help = [
        (
            label!(locale, plugin_guide_retainers),
            label!(locale, plugin_guide_uploads),
        ),
        (
            label!(locale, plugin_guide_old_install),
            label!(locale, plugin_guide_old_install_body),
        ),
        (
            label!(locale, plugin_guide_update),
            label!(locale, plugin_guide_update_body),
        ),
        (
            label!(locale, plugin_guide_capture),
            label!(locale, plugin_guide_capture_body),
        ),
    ];
    Ok(view! {
        <ul aria-label=(label!(locale, plugin_features)) data-testid="plugin-features">
            for (heading,body) in features {
                <li><h2>(heading)</h2><p>(body)</p></li>
            }
        </ul>
        <ol data-testid="plugin-install-guide">
            <li class="tc-plugin-card">
                <h2>(label!(locale, plugin_guide_install))</h2>
                <p>(label!(locale, plugin_guide_prerequisite))" "<a href="https://goatcorp.github.io/faq/" rel="noreferrer">(label!(locale, plugin_guide_launcher))" ↗︎"</a></p>
                if let Some(url) = &config.repository_url {
                    <p>(label!(locale, plugin_guide_repository_steps))</p>
                    <div class="tc-plugin-url">
                        <strong>(label!(locale, plugin_guide_repository))</strong>
                        <code class="tc-target" data-testid="plugin-repository-url">(url)</code>
                        <button type="button" hidden="hidden" class="tc-copy" data-copy=(url) aria-label=(label!(locale, api_docs_copy))>(label!(locale, api_docs_copy))</button>
                    </div>
                    <output id="tc-copy-status" aria-live="polite"></output>
                    <p>(label!(locale, plugin_guide_installer_steps))</p>
                }
                if let Some(version) = &config.latest_version {
                    <p>(label!(locale, plugin_guide_available))" "<code>(version)</code></p>
                } else {
                    <p role="status" data-testid="plugin-release-pending">(label!(locale, plugin_guide_pending))</p>
                }
            </li>
            <li class="tc-plugin-card">
                <h2>(label!(locale, plugin_guide_connect))</h2>
                if let Some(user) = user {
                    <p>(td_string!(locale, plugin_guide_signed_in, name = user.username.as_str()))</p>
                } else {
                    <a href="/login?next=/plugin" rel="external">(label!(locale, plugin_signin_button))" →"</a>
                }
                <p>(label!(locale, plugin_guide_connect_steps))</p>
                <p>(label!(locale, plugin_guide_approval))</p>
                <a href="/plugin/verify">(label!(locale, plugin_guide_connect_link))" →"</a>
            </li>
        </ol>
        <details class="tc-plugin-card" data-testid="plugin-setup-help">
            <summary>(label!(locale, plugin_guide_troubleshooting))</summary>
            <details><summary>(label!(locale, plugin_guide_code))</summary><p>(label!(locale, plugin_guide_phone))" "<a href="/plugin/verify">(label!(locale, plugin_guide_connect_link))</a></p></details>
            for (heading,body) in help {
                <details><summary>(heading)</summary><p>(body)</p></details>
            }
            if let Some(download) = &config.download_url {
                <details data-testid="plugin-manual-install">
                    <summary>(label!(locale, plugin_guide_manual))</summary>
                    <p>(label!(locale, plugin_guide_manual_body))</p>
                    <a href=(download) download="Ultros.zip">(label!(locale, plugin_guide_download))</a>
                </details>
            }
            if config.localhost {
                <details><summary>(label!(locale, plugin_guide_development))</summary><p>(label!(locale, plugin_guide_development_body))</p></details>
            }
            <a href="https://github.com/akarras/ultros/tree/main/plugins/dalamud" rel="noreferrer">(label!(locale, plugin_guide_developer_docs))" ↗︎"</a>
        </details>
    })
}

/// The four things a player decides about, each with the permissions behind it.
/// The game shows the same groups.
#[component]
async fn permissions(cx: &Cx, verify: bool, locale: Locale) -> ::topcoat::Result<impl View> {
    let groups = [
        (
            "lists",
            label!(locale, plugin_group_lists),
            label!(locale, plugin_group_lists_desc),
            vec![
                (
                    "lists:read",
                    label!(locale, plugin_scope_lists_read_label),
                    label!(locale, plugin_scope_lists_read_desc),
                ),
                (
                    "lists:write",
                    label!(locale, plugin_scope_lists_write_label),
                    label!(locale, plugin_scope_lists_write_desc),
                ),
            ],
        ),
        (
            "retainers",
            label!(locale, plugin_group_retainers),
            label!(locale, plugin_group_retainers_desc),
            vec![
                (
                    "retainers:read",
                    label!(locale, plugin_scope_retainers_read_label),
                    label!(locale, plugin_scope_retainers_read_desc),
                ),
                (
                    "retainers:register",
                    label!(locale, plugin_scope_retainers_register_label),
                    label!(locale, plugin_scope_retainers_register_desc),
                ),
                (
                    "retainers:upload",
                    label!(locale, plugin_scope_retainers_upload_label),
                    label!(locale, plugin_scope_retainers_upload_desc),
                ),
            ],
        ),
        (
            "gil",
            label!(locale, plugin_group_gil),
            label!(locale, plugin_group_gil_desc),
            vec![
                (
                    "gil:read",
                    label!(locale, plugin_scope_gil_read_label),
                    label!(locale, plugin_scope_gil_read_desc),
                ),
                (
                    "gil:write",
                    label!(locale, plugin_scope_gil_write_label),
                    label!(locale, plugin_scope_gil_write_desc),
                ),
            ],
        ),
    ];
    Ok(view! {
        <template id="tc-plugin-scopes">
            for (group,name,description,scopes) in groups {
                <div class="tc-plugin-group" data-group=(group)>
                    <label>
                        if verify {<input type="checkbox" data-all="">}
                        <span><strong>(name)</strong> if verify {<span>(description)</span>} </span>
                    </label>
                    <details>
                        <summary>(label!(locale, plugin_choose_separately))</summary>
                        for (value,name,description) in scopes {
                            scope(value: value, name: name, description: description, verify: verify)
                        }
                    </details>
                </div>
            }
            <div class="tc-plugin-group" data-group="alerts">
                scope(
                    value: "notifications",
                    name: label!(locale, plugin_group_alerts),
                    description: label!(locale, plugin_scope_notifications_desc),
                    verify: verify
                )
            </div>
        </template>
    })
}

#[component]
async fn scope(
    cx: &Cx,
    value: &'static str,
    name: &'static str,
    description: &'static str,
    verify: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <label data-scope=(value)>
            if verify {<input type="checkbox" name="scope" value=(value)>}
            <span><strong>(name)</strong> if verify {<span>(description)</span>} </span>
        </label>
    })
}

#[component]
async fn verification(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <form id="tc-plugin-select" method="post" hidden="hidden" autocomplete="off">
            <p id="tc-plugin-account"></p>
            <p>(label!(locale, plugin_code_instructions_prefix))<code>"/ultros"</code>(label!(locale, plugin_code_instructions_suffix))</p>
            <div class="tc-controls">
                <label for="plugin-code">(label!(locale, plugin_code_label))
                    <input id="plugin-code" name="user_code" required="required" maxlength="12" autocomplete="off" autocapitalize="characters" spellcheck="false" placeholder="ABCD-EFGH">
                </label>
                <button type="submit" data-testid="plugin-select" disabled="disabled">(label!(locale, plugin_review_connection_button))</button>
            </div>
        </form>
        <template id="tc-plugin-review">
            <div data-testid="plugin-review">
                <h3 tabindex="-1">(label!(locale, plugin_review_heading))</h3>
                <p class="tc-plugin-prompt"></p>
                <div class="tc-plugin-compare">
                    <p>(label!(locale, plugin_review_compare_code))</p>
                    <code></code>
                </div>
                <fieldset><legend>(label!(locale, plugin_review_choose_permissions))</legend></fieldset>
                <p class="tc-plugin-upload">(label!(locale, plugin_review_uploads_note))</p>
                <div class="tc-controls">
                    <button type="button" value="approve" data-testid="plugin-approve" disabled="disabled">(label!(locale, plugin_approve_button))</button>
                    <button type="button" class="tc-view-button" value="deny" data-testid="plugin-deny">(label!(locale, plugin_decline_button))</button>
                </div>
            </div>
        </template>
        <template id="tc-plugin-approved">
            <div data-testid="plugin-decision">
                <h3 tabindex="-1">(label!(locale, plugin_approved_heading))</h3>
                <p>(label!(locale, plugin_approved_body))</p>
                <a href="/plugin/devices">(label!(locale, plugin_connected_clients_link))" →"</a>
            </div>
        </template>
        <template id="tc-plugin-declined">
            <div data-testid="plugin-decision">
                <h3 tabindex="-1">(label!(locale, plugin_declined_heading))</h3>
                <p>(label!(locale, plugin_declined_body))</p>
                <a href="/plugin">(label!(locale, plugin_back_to_setup))" →"</a>
            </div>
        </template>
    })
}

#[component]
async fn clients(cx: &Cx, available: bool, locale: Locale) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div hidden="hidden" data-testid="plugin-devices">
            <p id="tc-plugin-account"></p>
            <p id="tc-plugin-empty">(label!(locale, plugin_devices_empty))</p>
            <div id="tc-plugin-sessions"></div>
            <div class="tc-controls">
                <button id="tc-plugin-refresh" type="button">(label!(locale, plugin_devices_refresh))</button>
                if available {<a href="/plugin/verify">(label!(locale, plugin_devices_connect_button))" →"</a>}
            </div>
        </div>
        <template id="tc-plugin-device">
            <article class="tc-plugin-device">
                <h3></h3>
                <p class="tc-plugin-access"></p>
                <p class="tc-plugin-dates"></p>
                <button class="tc-view-button" type="button" data-testid="plugin-revoke">(label!(locale, plugin_devices_disconnect))</button>
            </article>
        </template>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn topcoat_plugin_components_render_localized_copy_without_leptos() {
        let info = PluginWebsiteInfo {
            enabled: true,
            localhost: false,
            origin: "https://ultros.app".to_owned(),
            minimum_version: Some("1.0.0.0".to_owned()),
            latest_version: Some("1.3.0.0".to_owned()),
            repository_url: Some("https://ultros.app/plugin/repo.json".to_owned()),
            download_url: Some("https://ultros.app/plugin/Ultros.zip".to_owned()),
        };
        let info = &info;
        let cx = &Cx::new();
        let en_html = view! {
            guide(config: info, user: None, locale: Locale::en)
            permissions(verify: true, locale: Locale::en)
            verification(locale: Locale::en)
            clients(available: true, locale: Locale::en)
        }
        .single()
        .await
        .unwrap()
        .render(cx);
        let ja_html = view! {
            guide(config: info, user: None, locale: Locale::ja)
            permissions(verify: true, locale: Locale::ja)
            verification(locale: Locale::ja)
            clients(available: true, locale: Locale::ja)
        }
        .single()
        .await
        .unwrap()
        .render(cx);

        assert!(en_html.contains(td_string!(Locale::en, plugin_guide_install)));
        assert!(en_html.contains(td_string!(Locale::en, plugin_approve_button)));
        assert!(ja_html.contains(td_string!(Locale::ja, plugin_guide_install)));
        assert!(ja_html.contains(td_string!(Locale::ja, plugin_approve_button)));
        assert!(ja_html.contains(td_string!(Locale::ja, plugin_devices_disconnect)));
        assert_ne!(ja_html, en_html);
        assert_eq!(en_html.matches("name=\"scope\"").count(), 8);
        assert_eq!(en_html.matches("data-group=").count(), 4);
    }
}
