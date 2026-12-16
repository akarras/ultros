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
// as classic. Other languages still use the localized application.
macro_rules! label {
    ($name:ident) => {
        td_string!(Locale::en, $name)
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
    let guide_path = matches!(site.path, "/plugin" | "/plugin/");
    let verify = site.path == "/plugin/verify";
    let devices = site.path == "/plugin/devices";
    let labs = cookie(site.headers, DALAMUD_COOKIE).as_deref() == Some("true");
    let info = if labs { info(site).await } else { None };
    let available = info.as_ref().is_some_and(setup_available);
    let title = match site.path {
        "/plugin" | "/plugin/" => label!(plugin_guide_title),
        "/plugin/verify" => label!(plugin_verify_title),
        "/plugin/devices" => label!(plugin_devices_title),
        _ => label!(plugin_not_found_title),
    };
    let cx = &Cx::new();
    let content = view! {
        <div id="tc-plugin">
            <h1>(if available {label!(plugin_heading)} else {label!(plugin_nav)})</h1>
            if available {
                <nav class="tc-tabs" aria-label=(label!(plugin_nav))>
                    for (path,name,here) in [
                        ("/plugin",label!(plugin_nav_guide),guide_path),
                        ("/plugin/verify",label!(plugin_nav_connect),verify),
                        ("/plugin/devices",label!(plugin_nav_clients),devices)
                    ] {
                        <a href=(path) aria-current=(here.to_string())>(name)</a>
                    }
                </nav>
            }
            if labs {
                <aside class="tc-plugin-note" role="note">
                    <p>(label!(plugin_labs_warning))</p>
                    if let Some(config) = info.as_ref().filter(|c|c.localhost) {
                        <p><strong>(label!(plugin_guide_development))" · "</strong>"Use a localhost-enabled plugin connected to "<code>(&config.origin)</code>". Production connections are separate."</p>
                    }
                </aside>
            }
            if !guide_path && !verify && !devices {
                <p>(label!(plugin_not_found_body))" "<a href="/plugin">(label!(plugin_not_found_link))</a></p>
            } else if !labs {
                <div class="tc-plugin-card" data-testid="plugin-labs-required">
                    <p>(label!(plugin_labs_required))</p>
                    <a href="/settings#labs">(label!(plugin_labs_settings))" →"</a>
                </div>
            } else if guide_path {
                if let Some(config) = info.as_ref() {
                    if available {
                        guide(config: config, user: user)
                    } else {
                        <p role="status" data-testid="plugin-unavailable">(label!(plugin_guide_unavailable))</p>
                        <a href="/">"Home"</a>
                    }
                } else {
                    <p role="status">(label!(plugin_guide_retry))</p>
                }
            } else {
                <section class="tc-plugin-card">
                    <h2>(if verify {label!(plugin_verify_heading)} else {label!(plugin_devices_heading)})</h2>
                    if devices { <p>(label!(plugin_devices_intro))</p> }
                    if !info.as_ref().is_some_and(|config|config.enabled) {
                        <p>(label!(plugin_connections_unavailable))</p>
                    } else if devices && user.is_none() {
                        sign_in(next: "/plugin/devices")
                    } else {
                        <div data-plugin-controls=(if devices {"devices"} else if user.is_some() {"verify"} else {"signin"})>
                            <p role="status" id="tc-plugin-status">(label!(plugin_preparing_connection))</p>
                            <p role="alert" id="tc-plugin-error"></p>
                            <noscript><p>"Enable JavaScript to review or manage a game connection."</p></noscript>
                            if user.is_none() {
                                <template id="tc-plugin-signin">
                                    <div data-testid="plugin-link-ready">
                                        sign_in(next: "/plugin/verify")
                                    </div>
                                </template>
                            } else {
                                permissions(verify: verify)
                                if verify { verification() } else { clients(available: available) }
                            }
                            <a href=(site.path) id="tc-plugin-retry" hidden="hidden">(label!(plugin_start_again))</a>
                        </div>
                    }
                </section>
                if verify {
                    <p>(label!(plugin_need_install))" "<a href="/plugin">(label!(plugin_follow_setup_guide))</a></p>
                }
            }
        </div>
    }.single().await.ok()?.render(cx);
    let mut page = site.page(
        String::new(),
        label!(plugin_guide_prices_body).into(),
        content,
    );
    page.title = title.into();
    page.noindex = true;
    page.styles = &["plugin"];
    Some(page)
}

#[component]
async fn sign_in(cx: &Cx, next: &'static str) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <p>(label!(plugin_signin_intro))</p>
        <a href=(format!("/login?next={next}")) rel="external">(label!(plugin_signin_button))" →"</a>
    })
}

#[component]
async fn guide(
    cx: &Cx,
    config: &PluginWebsiteInfo,
    user: Option<&UserData>,
) -> ::topcoat::Result<impl View> {
    let features = [
        (
            label!(plugin_guide_prices),
            label!(plugin_guide_prices_body),
        ),
        (label!(plugin_guide_lists), label!(plugin_guide_lists_body)),
        (
            label!(plugin_guide_retainers),
            label!(plugin_guide_retainers_body),
        ),
        (
            label!(plugin_guide_alerts),
            label!(plugin_guide_alerts_body),
        ),
    ];
    let help = [
        (label!(plugin_guide_retainers), label!(plugin_guide_uploads)),
        (
            label!(plugin_guide_old_install),
            label!(plugin_guide_old_install_body),
        ),
        (
            label!(plugin_guide_update),
            label!(plugin_guide_update_body),
        ),
        (
            label!(plugin_guide_capture),
            label!(plugin_guide_capture_body),
        ),
    ];
    Ok(view! {
        <ul aria-label=(label!(plugin_features)) data-testid="plugin-features">
            for (heading,body) in features {
                <li><h2>(heading)</h2><p>(body)</p></li>
            }
        </ul>
        <ol data-testid="plugin-install-guide">
            <li class="tc-plugin-card">
                <h2>(label!(plugin_guide_install))</h2>
                <p>(label!(plugin_guide_prerequisite))" "<a href="https://goatcorp.github.io/faq/" rel="noreferrer">(label!(plugin_guide_launcher))" ↗"</a></p>
                if let Some(url) = &config.repository_url {
                    <p>(label!(plugin_guide_repository_steps))</p>
                    <div class="tc-plugin-url">
                        <strong>(label!(plugin_guide_repository))</strong>
                        <code class="tc-target" data-testid="plugin-repository-url">(url)</code>
                        <button type="button" hidden="hidden" class="tc-copy" data-copy=(url) aria-label="Copy repository URL">"Copy"</button>
                    </div>
                    <output id="tc-copy-status" aria-live="polite"></output>
                    <p>(label!(plugin_guide_installer_steps))</p>
                }
                if let Some(version) = &config.latest_version {
                    <p>(label!(plugin_guide_available))" "<code>(version)</code></p>
                } else {
                    <p role="status" data-testid="plugin-release-pending">(label!(plugin_guide_pending))</p>
                }
            </li>
            <li class="tc-plugin-card">
                <h2>(label!(plugin_guide_connect))</h2>
                if let Some(user) = user {
                    <p>"Signed in as "<strong>(&user.username)</strong></p>
                } else {
                    <a href="/login?next=/plugin" rel="external">(label!(plugin_signin_button))" →"</a>
                }
                <p>(label!(plugin_guide_connect_steps))</p>
                <p>(label!(plugin_guide_approval))</p>
                <a href="/plugin/verify">(label!(plugin_guide_connect_link))" →"</a>
            </li>
        </ol>
        <details class="tc-plugin-card" data-testid="plugin-setup-help">
            <summary>(label!(plugin_guide_troubleshooting))</summary>
            <details><summary>(label!(plugin_guide_code))</summary><p>(label!(plugin_guide_phone))" "<a href="/plugin/verify">(label!(plugin_guide_connect_link))</a></p></details>
            for (heading,body) in help {
                <details><summary>(heading)</summary><p>(body)</p></details>
            }
            if let Some(download) = &config.download_url {
                <details data-testid="plugin-manual-install">
                    <summary>(label!(plugin_guide_manual))</summary>
                    <p>(label!(plugin_guide_manual_body))</p>
                    <a href=(download) download="Ultros.zip">(label!(plugin_guide_download))</a>
                </details>
            }
            if config.localhost {
                <details><summary>(label!(plugin_guide_development))</summary><p>(label!(plugin_guide_development_body))</p></details>
            }
            <a href="https://github.com/akarras/ultros/tree/main/plugins/dalamud" rel="noreferrer">(label!(plugin_guide_developer_docs))" ↗"</a>
        </details>
    })
}

#[component]
async fn permissions(cx: &Cx, verify: bool) -> ::topcoat::Result<impl View> {
    let scopes = [
        (
            "notifications",
            label!(plugin_scope_notifications_label),
            label!(plugin_scope_notifications_desc),
        ),
        (
            "lists:read",
            label!(plugin_scope_lists_read_label),
            label!(plugin_scope_lists_read_desc),
        ),
        (
            "lists:write",
            label!(plugin_scope_lists_write_label),
            label!(plugin_scope_lists_write_desc),
        ),
        (
            "retainers:read",
            label!(plugin_scope_retainers_read_label),
            label!(plugin_scope_retainers_read_desc),
        ),
        (
            "retainers:register",
            label!(plugin_scope_retainers_register_label),
            label!(plugin_scope_retainers_register_desc),
        ),
        (
            "retainers:upload",
            label!(plugin_scope_retainers_upload_label),
            label!(plugin_scope_retainers_upload_desc),
        ),
        (
            "gil:read",
            label!(plugin_scope_gil_read_label),
            label!(plugin_scope_gil_read_desc),
        ),
        (
            "gil:write",
            label!(plugin_scope_gil_write_label),
            label!(plugin_scope_gil_write_desc),
        ),
    ];
    Ok(view! {
        <template id="tc-plugin-scopes">
            for (value,name,description) in scopes {
                <label data-scope=(value)>
                    if verify {<input type="checkbox" name="scope" value=(value)>}
                    <span><strong>(name)</strong> if verify {<span>(description)</span>} </span>
                </label>
            }
        </template>
    })
}

#[component]
async fn verification(cx: &Cx) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <form id="tc-plugin-select" method="post" hidden="hidden" autocomplete="off">
            <p id="tc-plugin-account"></p>
            <p>(label!(plugin_code_instructions_prefix))<code>"/ultros"</code>(label!(plugin_code_instructions_suffix))</p>
            <div class="tc-controls">
                <label for="plugin-code">(label!(plugin_code_label))
                    <input id="plugin-code" name="user_code" required="required" maxlength="12" autocomplete="off" autocapitalize="characters" spellcheck="false" placeholder="ABCD-EFGH">
                </label>
                <button type="submit" data-testid="plugin-select" disabled="disabled">(label!(plugin_review_connection_button))</button>
            </div>
        </form>
        <template id="tc-plugin-review">
            <div data-testid="plugin-review">
                <h3 tabindex="-1">(label!(plugin_review_heading))</h3>
                <p class="tc-plugin-prompt"></p>
                <div class="tc-plugin-compare">
                    <p>(label!(plugin_review_compare_code))</p>
                    <code></code>
                </div>
                <fieldset><legend>(label!(plugin_review_choose_permissions))</legend></fieldset>
                <p class="tc-plugin-upload">(label!(plugin_review_uploads_note))</p>
                <div class="tc-controls">
                    <button type="button" value="approve" data-testid="plugin-approve" disabled="disabled">(label!(plugin_approve_button))</button>
                    <button type="button" class="tc-view-button" value="deny" data-testid="plugin-deny">(label!(plugin_decline_button))</button>
                </div>
            </div>
        </template>
        <template id="tc-plugin-approved">
            <div data-testid="plugin-decision">
                <h3 tabindex="-1">(label!(plugin_approved_heading))</h3>
                <p>(label!(plugin_approved_body))</p>
                <a href="/plugin/devices">(label!(plugin_connected_clients_link))" →"</a>
            </div>
        </template>
        <template id="tc-plugin-declined">
            <div data-testid="plugin-decision">
                <h3 tabindex="-1">(label!(plugin_declined_heading))</h3>
                <p>(label!(plugin_declined_body))</p>
                <a href="/plugin">(label!(plugin_back_to_setup))" →"</a>
            </div>
        </template>
    })
}

#[component]
async fn clients(cx: &Cx, available: bool) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <div hidden="hidden" data-testid="plugin-devices">
            <p id="tc-plugin-account"></p>
            <p id="tc-plugin-empty">(label!(plugin_devices_empty))</p>
            <div id="tc-plugin-sessions"></div>
            <div class="tc-controls">
                <button id="tc-plugin-refresh" type="button">(label!(plugin_devices_refresh))</button>
                if available {<a href="/plugin/verify">(label!(plugin_devices_connect_button))" →"</a>}
            </div>
        </div>
        <template id="tc-plugin-device">
            <article class="tc-plugin-device">
                <h3></h3>
                <p class="tc-plugin-access"></p>
                <p class="tc-plugin-dates"></p>
                <button class="tc-view-button" type="button" data-testid="plugin-revoke">(label!(plugin_devices_disconnect))</button>
            </article>
        </template>
    })
}
