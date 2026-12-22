use super::*;

fn channel(method: &EndpointMethod) -> String {
    match method {
        EndpointMethod::InApp {} => "This site · Inbox".into(),
        EndpointMethod::WebPush { .. } => "Web Push".into(),
        EndpointMethod::InGame { .. } => "In game".into(),
        EndpointMethod::Webhook { .. } => "Discord webhook".into(),
        EndpointMethod::DiscordDm { .. } => "Discord DM".into(),
        EndpointMethod::DiscordChannel {
            channel_name,
            guild_name,
            channel_id,
            ..
        } => format!(
            "{} · #{}",
            guild_name.as_deref().unwrap_or("Discord"),
            channel_name
                .clone()
                .unwrap_or_else(|| channel_id.to_string())
        ),
    }
}

#[component]
pub(super) async fn delivery(
    cx: &Cx,
    viewer: u64,
    targets: &[Endpoint],
    guilds: Option<Vec<DiscordWritableGuild>>,
    discord: bool,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <section id="tc-destinations">
            <div class="tc-title"><h2>"Where alerts go"</h2></div>
            <ul class="tc-roster">
                for ep in targets{
                    <li data-destination=(ep.id)>
                        <div>
                            <strong>(&ep.name)</strong><small>(channel(&ep.method))</small>
                            if ep.disabled_reason.is_some(){<small class="tc-loss">"Delivery disabled. Check access, then send a test to retry."</small>}
                        </div>
                        <div class="tc-controls">
                            if !matches!(&ep.method,EndpointMethod::InApp{}){
                                <form method="post" action=(ACTION)>
                                    <input type="hidden" name="viewer" value=(viewer)>
                                    <input type="hidden" name="id" value=(ep.id)>
                                    <button name="action" value="test" class="tc-secondary">"Send test"</button>
                                </form>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(format!("More for {}",ep.name))></summary>
                                    <div>
                                        if !matches!(&ep.method,EndpointMethod::InGame{..}){
                                            <form method="post" action=(ACTION)>
                                                <input type="hidden" name="viewer" value=(viewer)>
                                                <input type="hidden" name="id" value=(ep.id)>
                                                <label>"Name"<input required="required" maxlength="100" name="name" value=(&ep.name)></label>
                                                <button name="action" value="rename">"Rename"</button>
                                            </form>
                                        }
                                        <details>
                                            <summary>"Remove"</summary>
                                            <form method="post" action=(ACTION) data-push=(matches!(&ep.method,EndpointMethod::WebPush{..}).to_string())>
                                                <input type="hidden" name="viewer" value=(viewer)>
                                                <input type="hidden" name="id" value=(ep.id)>
                                                <button name="action" value="remove" class="tc-revoke">"Confirm removal"</button>
                                            </form>
                                        </details>
                                    </div>
                                </details>
                            }else{<span class="tc-dim">"Included with your account"</span>}
                        </div>
                    </li>
                }
            </ul>
            <section class="tc-preference" id="tc-new-destination">
                <h2>"Add destination"</h2>
                <div class="tc-controls">
                    <form method="post" action=(ACTION)>
                        <input type="hidden" name="viewer" value=(viewer)>
                        <button name="action" value="dm">"Add Discord DM"</button>
                    </form>
                    <button type="button" id="tc-push-enable" hidden="hidden">"Enable browser push"</button>
                    <a href="/plugin/devices">"Manage game devices"</a>
                </div>
                <p class="tc-push-status" role="status"></p>
                <details open=(discord)>
                    <summary>"Discord server channel"</summary>
                    <p>"Choose a channel where the Ultros bot can post. You must have permission to manage the server."</p>
                    if discord{
                        if let Some(servers)=guilds{
                            if servers.is_empty(){<p>"No eligible channels. "<a href="/bot">"Check bot setup"</a></p>}
                            else{
                                <form class="tc-controls" method="post" action=(ACTION)>
                                    <input type="hidden" name="viewer" value=(viewer)>
                                    <label>"Channel"<select name="channel" required="required">
                                        <option value="">"Choose channel"</option>
                                        for server in servers{
                                            <optgroup label=(&server.name)>
                                                for row in server.channels{
                                                    <option value=(row.id)>"#"(&row.name)</option>
                                                }
                                            </optgroup>
                                        }
                                    </select></label>
                                    <button name="action" value="channel">"Add channel"</button>
                                </form>
                            }
                        }else{<p role="status">"Couldn’t load Discord channels. "<a href="?tab=destinations&discord=1#tc-new-destination">"Try again"</a></p>}
                    }else{<p><a href="?tab=destinations&discord=1#tc-new-destination">"Load my Discord channels"</a></p>}
                    <form class="tc-controls" method="post" action=(ACTION)>
                        <input type="hidden" name="viewer" value=(viewer)>
                        <label>"Or use a channel ID"<input name="channel" inputmode="numeric" pattern="[0-9]+" maxlength="19" required="required"></label>
                        <button name="action" value="channel">"Add by ID"</button>
                    </form>
                </details>
                <details>
                    <summary>"Discord webhook"</summary>
                    <form method="post" action=(ACTION) class="tc-controls">
                        <input type="hidden" name="viewer" value=(viewer)>
                        <label>"Display name"<input name="name" maxlength="100" required="required"></label>
                        <label>"Webhook URL"<input type="password" name="webhook" maxlength="2048" required="required" autocomplete="off"></label>
                        <button name="action" value="webhook">"Add webhook"</button>
                    </form>
                </details>
            </section>
        </section>
    })
}
