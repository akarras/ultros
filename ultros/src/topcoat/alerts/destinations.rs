use super::*;

fn channel_in(locale: Locale, method: &EndpointMethod) -> String {
    let is_en = locale == Locale::en;
    match method {
        EndpointMethod::InApp {} => {
            if is_en {
                "This site · Inbox".into()
            } else {
                td_string!(locale, endpoints_method_in_app).to_owned()
            }
        }
        EndpointMethod::WebPush { .. } => {
            if is_en {
                "Web Push".into()
            } else {
                td_string!(locale, endpoints_method_web_push).to_owned()
            }
        }
        EndpointMethod::InGame { .. } => {
            if is_en {
                "In game".into()
            } else {
                td_string!(locale, endpoints_method_in_game).to_owned()
            }
        }
        EndpointMethod::Webhook { .. } => {
            if is_en {
                "Discord webhook".into()
            } else {
                td_string!(locale, endpoints_method_webhook).to_owned()
            }
        }
        EndpointMethod::DiscordDm { .. } => {
            td_string!(locale, endpoints_method_discord_dm).to_owned()
        }
        EndpointMethod::DiscordChannel {
            channel_name,
            guild_name,
            channel_id,
            ..
        } => {
            if is_en {
                format!(
                    "{} · #{}",
                    guild_name.as_deref().unwrap_or("Discord"),
                    channel_name
                        .clone()
                        .unwrap_or_else(|| channel_id.to_string())
                )
            } else {
                match (channel_name.as_deref(), guild_name.as_deref()) {
                    (Some(channel), Some(guild)) => td_string!(
                        locale,
                        endpoints_method_discord_channel_in_guild,
                        channel = channel,
                        guild = guild
                    ),
                    (Some(channel), None) => {
                        td_string!(locale, endpoints_method_discord_channel, channel = channel)
                    }
                    _ => td_string!(
                        locale,
                        endpoints_method_discord_channel_id,
                        channel_id = channel_id
                    ),
                }
            }
        }
    }
}

#[component]
pub(super) async fn delivery(
    cx: &Cx,
    locale: Locale,
    q: &Query,
    viewer: u64,
    targets: &[Endpoint],
    guilds: Option<Vec<DiscordWritableGuild>>,
    discord: bool,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let heading = if is_en {
        "Where alerts go"
    } else {
        td_string!(locale, endpoints_heading)
    };
    let disabled_notice = if is_en {
        "Delivery disabled. Check access, then send a test to retry."
    } else {
        td_string!(locale, endpoints_disabled_notice)
    };
    let send_test = if is_en {
        "Send test"
    } else {
        td_string!(locale, endpoints_test_button)
    };
    let name_label = td_string!(locale, endpoints_name_label);
    let rename_btn = if is_en {
        "Rename"
    } else {
        td_string!(locale, save)
    };
    let remove_label = td_string!(locale, lists_workspace_remove);
    let confirm_remove = if is_en {
        "Confirm removal"
    } else {
        td_string!(locale, endpoints_delete_aria)
    };
    let add_dest = if is_en {
        "Add destination"
    } else {
        td_string!(locale, endpoints_add_endpoint)
    };
    let add_dm = if is_en {
        "Add Discord DM"
    } else {
        td_string!(locale, endpoints_discord_dm_me)
    };
    let enable_push = if is_en {
        "Enable browser push"
    } else {
        td_string!(locale, endpoints_enable_browser_push)
    };
    let manage_devices = if is_en {
        "Manage game devices"
    } else {
        td_string!(locale, endpoints_manage_game_clients)
    };
    let discord_channel_summary = if is_en {
        "Discord server channel"
    } else {
        td_string!(locale, endpoints_discord_channel)
    };
    let no_channels_msg = if is_en {
        "No eligible channels. "
    } else {
        td_string!(locale, endpoints_no_discord_servers)
    };
    let channel_label = td_string!(locale, endpoints_channel_label);
    let add_channel_btn = if is_en {
        "Add channel"
    } else {
        td_string!(locale, endpoints_create_button)
    };
    let retry_label = if is_en {
        "Try again"
    } else {
        td_string!(locale, connected_regions_retry)
    };
    let webhook_summary = if is_en {
        "Discord webhook"
    } else {
        td_string!(locale, endpoints_method_webhook)
    };
    let webhook_url_label = td_string!(locale, endpoints_webhook_url);
    let add_webhook_btn = if is_en {
        "Add webhook"
    } else {
        td_string!(locale, endpoints_create_button)
    };
    Ok(view! {
        <section id="tc-destinations">
            <div class="tc-title"><h2>(heading)</h2></div>
            <ul class="tc-roster">
                for ep in targets{
                    let game = matches!(&ep.method,EndpointMethod::InGame{..});
                    let disconnected = game && ep.disabled_reason.as_deref()==Some("Game client disconnected");
                    <li data-destination=(ep.id)>
                        <div>
                            <strong>(&ep.name)</strong><small>(channel_in(locale, &ep.method))</small>
                            if disconnected{<small class="tc-loss">(td_string!(locale, endpoints_game_disconnected))</small>}
                            else if ep.disabled_reason.is_some(){<small class="tc-loss">(disabled_notice)</small>}
                        </div>
                        <div class="tc-controls">
                            if !matches!(&ep.method,EndpointMethod::InApp{}){
                                if !disconnected{
                                    <form method="post" action=(ACTION)>
                                        (q.lang_field())
                                        <input type="hidden" name="viewer" value=(viewer)>
                                        <input type="hidden" name="id" value=(ep.id)>
                                        <button name="action" value="test" class="tc-secondary">(send_test)</button>
                                    </form>
                                }
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(format!("More for {}",ep.name))></summary>
                                    <div>
                                        if !game{
                                            <form method="post" action=(ACTION)>
                                                (q.lang_field())
                                                <input type="hidden" name="viewer" value=(viewer)>
                                                <input type="hidden" name="id" value=(ep.id)>
                                                <label>(name_label)<input required="required" maxlength="100" name="name" value=(&ep.name)></label>
                                                <button name="action" value="rename">(rename_btn)</button>
                                            </form>
                                        }
                                        <details>
                                            <summary>(if game { td_string!(locale, endpoints_remove_game_client) } else { remove_label })</summary>
                                            <form method="post" action=(ACTION) data-push=(matches!(&ep.method,EndpointMethod::WebPush{..}).to_string())>
                                                (q.lang_field())
                                                <input type="hidden" name="viewer" value=(viewer)>
                                                <input type="hidden" name="id" value=(ep.id)>
                                                if game{
                                                    <p id=(format!("tc-disconnect-{}",ep.id))>(td_string!(locale, endpoints_remove_game_confirm))</p>
                                                    <button name="action" value="remove" class="tc-revoke" aria-describedby=(format!("tc-disconnect-{}",ep.id))>(td_string!(locale, endpoints_remove_game_client))</button>
                                                }else{
                                                    <button name="action" value="remove" class="tc-revoke">(confirm_remove)</button>
                                                }
                                            </form>
                                        </details>
                                    </div>
                                </details>
                            }else{<span class="tc-dim">(if is_en { "Included with your account" } else { td_string!(locale, endpoints_method_in_app) })</span>}
                        </div>
                    </li>
                }
            </ul>
            <section class="tc-preference" id="tc-new-destination">
                <h2>(add_dest)</h2>
                <div class="tc-controls">
                    <form method="post" action=(ACTION)>
                        (q.lang_field())
                        <input type="hidden" name="viewer" value=(viewer)>
                        <button name="action" value="dm">(add_dm)</button>
                    </form>
                    <button type="button" id="tc-push-enable" hidden="hidden">(enable_push)</button>
                    <a href="/plugin/devices">(manage_devices)</a>
                </div>
                <p class="tc-push-status" role="status"></p>
                <details open=(discord)>
                    <summary>(discord_channel_summary)</summary>
                    if is_en {
                        <p>"Choose a channel where the Ultros bot can post. You must have permission to manage the server."</p>
                    }
                    if discord{
                        if let Some(servers)=guilds{
                            if servers.is_empty(){<p>(no_channels_msg)" "<a href=(q.nav("/bot"))>(if is_en { "Check bot setup" } else { td_string!(locale, discord_bot) })</a></p>}
                            else{
                                <form class="tc-controls" method="post" action=(ACTION)>
                                    (q.lang_field())
                                    <input type="hidden" name="viewer" value=(viewer)>
                                    <label>(channel_label)<select name="channel" required="required">
                                        <option value="">(if is_en { "Choose channel" } else { td_string!(locale, endpoints_err_channel_required) })</option>
                                        for server in servers{
                                            <optgroup label=(&server.name)>
                                                for row in server.channels{
                                                    <option value=(row.id)>"#"(&row.name)</option>
                                                }
                                            </optgroup>
                                        }
                                    </select></label>
                                    <button name="action" value="channel">(add_channel_btn)</button>
                                </form>
                            }
                        }else{<p role="status">"Couldn’t load Discord channels. "<a href=(q.nav("?tab=destinations&discord=1#tc-new-destination"))>(retry_label)</a></p>}
                    }else{<p><a href=(q.nav("?tab=destinations&discord=1#tc-new-destination"))>(if is_en { "Load my Discord channels" } else { td_string!(locale, endpoints_discord_channel) })</a></p>}
                    <form class="tc-controls" method="post" action=(ACTION)>
                        (q.lang_field())
                        <input type="hidden" name="viewer" value=(viewer)>
                        <label>(if is_en { "Or use a channel ID" } else { channel_label })<input name="channel" inputmode="numeric" pattern="[0-9]+" maxlength="19" required="required"></label>
                        <button name="action" value="channel">(if is_en { "Add by ID" } else { add_channel_btn })</button>
                    </form>
                </details>
                <details>
                    <summary>(webhook_summary)</summary>
                    <form method="post" action=(ACTION) class="tc-controls">
                        (q.lang_field())
                        <input type="hidden" name="viewer" value=(viewer)>
                        <label>(if is_en { "Display name" } else { name_label })<input name="name" maxlength="100" required="required"></label>
                        <label>(webhook_url_label)<input type="password" name="webhook" maxlength="2048" required="required" autocomplete="off"></label>
                        <button name="action" value="webhook">(add_webhook_btn)</button>
                    </form>
                </details>
            </section>
        </section>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_game_removal_warns_of_disconnection_and_disconnected_clients_cannot_test() {
        let targets = &[
            Endpoint {
                id: 1,
                name: "Game".into(),
                method: EndpointMethod::InGame {
                    device_id: "one".into(),
                },
                disabled_reason: None,
            },
            Endpoint {
                id: 2,
                name: "Old game".into(),
                method: EndpointMethod::InGame {
                    device_id: "two".into(),
                },
                disabled_reason: Some("Game client disconnected".into()),
            },
            Endpoint {
                id: 3,
                name: "Discord".into(),
                method: EndpointMethod::DiscordDm { user_id: 42 },
                disabled_reason: None,
            },
        ];
        for locale in [Locale::en, Locale::ja] {
            let query = Query::parse(&"/alerts?lang=ja&tab=destinations".parse().unwrap());
            let cx = &Cx::new();
            let html = view! {
                delivery(locale:locale,q:&query,viewer:42,targets:targets,guilds:None,discord:false)
            }
            .single()
            .await
            .unwrap()
            .render(cx);
            assert_eq!(
                html.matches(r#"name="lang" value="ja""#).count(),
                html.matches("<form ").count()
            );
            let mut rows = html.split("data-destination=").skip(1);
            let warning = td_string!(locale, endpoints_remove_game_confirm);
            for id in [1, 2] {
                let row = rows.next().unwrap();
                assert!(row.contains(warning));
                assert!(row.contains(&format!(r#"aria-describedby="tc-disconnect-{id}""#)));
                assert_eq!(row.contains(r#"value="test""#), id == 1);
                assert_eq!(
                    row.contains(td_string!(locale, endpoints_game_disconnected)),
                    id == 2
                );
                assert!(!row.contains(r#"value="rename""#));
            }
            let dm = rows.next().unwrap();
            assert!(!dm.contains(warning));
            assert!(dm.contains(r#"value="remove""#));
        }
    }
}
