//! Members, invitations and sharing. A screen can expose a privileged control
//! only after a server read. POST handlers use the original account APIs too.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_api_types::{list::ListPermission, user::*};
use ultros_app::i18n::{Locale, td_string};

pub(super) mod actions;
mod detail;
mod sharing;
pub(super) use detail::group;
pub(super) use sharing::share;

pub(super) const ACTION: &str = "/market-beta/access";

pub(super) fn moment_in(
    locale: Locale,
    at: chrono::DateTime<chrono::Utc>,
) -> ::topcoat::view::Unescaped<String> {
    if locale == Locale::en {
        return moment(at);
    }
    let exact = at.format("%Y-%m-%d %H:%M UTC");
    let stamp = at.format("%Y-%m-%dT%H:%M:%SZ");
    let text = i18n::format_date_short(locale, at);
    ::topcoat::view::Unescaped::new_unchecked(format!(
        r#"<time datetime="{stamp}" title="{exact}">{text}</time>"#
    ))
}

/// Where the members come from. A group somebody runs by hand needs no label.
fn source_in(locale: Locale, group: &UserGroup) -> Option<&'static str> {
    let is_en = locale == Locale::en;
    if group.frozen_reason.is_some() {
        return Some(if is_en {
            "No longer synced"
        } else {
            td_string!(locale, groups_badge_frozen)
        });
    }
    match group.source {
        GroupSource::Manual => None,
        GroupSource::DiscordGuild => Some(if is_en {
            "Discord server"
        } else {
            td_string!(locale, groups_discord_linked)
        }),
        GroupSource::DiscordGuildMirrored => Some(if is_en {
            "Mirrored from Discord"
        } else {
            td_string!(locale, groups_badge_synced)
        }),
    }
}

fn permission_in(locale: Locale, value: ListPermission) -> &'static str {
    let is_en = locale == Locale::en;
    match value {
        ListPermission::Write => td_string!(locale, permission_write),
        ListPermission::Read => td_string!(locale, permission_read),
        ListPermission::Owner => td_string!(locale, groups_owner),
        ListPermission::None => {
            if is_en {
                "No access"
            } else {
                td_string!(locale, none)
            }
        }
    }
}

fn message_in(locale: Locale, q: &Query) -> &'static str {
    if locale == Locale::en {
        return match q.get("status") {
            "changed" => "The signed-in account changed. Review the account and try again.",
            "failed" => "Couldn’t make that change. Check your permissions and refresh the page.",
            "invalid" => {
                "This link may have expired or reached its limit. Ask the owner for a new link."
            }
            "joined" => "Invitation accepted.",
            "created" => "Group created.",
            "released" => "You left the group.",
            "removed" => "Group deleted.",
            "member" => "Membership updated.",
            "role" => "Role updated.",
            "sync" => "Sync requested. Discord changes can take a moment to appear.",
            "recent" => "Discord recently synced this group. Try again later.",
            "invite" => "Your new invitation is ready to copy.",
            "revoked" => "Invite revoked. People who already joined keep their access.",
            "access" => "Sharing updated.",
            _ => "",
        };
    }
    match q.get("status") {
        "changed" => td_string!(locale, list_account_changed_help),
        "failed" => td_string!(locale, error),
        "invalid" => td_string!(locale, online_invite_failed),
        "joined" => td_string!(locale, groups_member_added),
        "created" => td_string!(locale, groups_group_created),
        "released" => td_string!(locale, groups_left_group),
        "removed" => td_string!(locale, groups_group_deleted),
        "member" => td_string!(locale, groups_member_added),
        "role" => td_string!(locale, groups_role_created),
        "sync" => td_string!(locale, groups_sync_started),
        "recent" => td_string!(locale, groups_sync_recently),
        "invite" => td_string!(locale, groups_invite_copied),
        "revoked" => td_string!(locale, groups_invite_deleted),
        "access" => td_string!(locale, save),
        _ => "",
    }
}

async fn sign_in(site: &Site<'_>, title: &str, description: &str) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let next = form_urlencoded::Serializer::new(String::from("/login?"))
        .append_pair("next", site.path)
        .finish();
    let blank_title = if is_en {
        "Trade together"
    } else {
        td_string!(locale, groups_empty_title)
    };
    let sign_in_label = td_string!(locale, sign_in_discord);
    let page = markup! {
        <section class="tc-access">
            <div class="tc-title"><h1>(title)</h1></div>
            (blank(
                "BiGroupSolid",
                blank_title,
                description,
                &next,
                sign_in_label,
            ))
        </section>
    };
    Some(site.page(title.into(), description.into(), page))
}

pub(super) async fn index(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = td_string!(locale, groups_page_heading);
    let description = if is_en {
        "Share lists with friends, a free company or selected Discord roles."
    } else {
        td_string!(locale, groups_meta_desc)
    };
    let Some(user) = user else {
        return sign_in(site, title, description).await;
    };
    let q = &site.query;
    let status = message_in(locale, q);
    let db = &site.state.db;
    let discord = q.get("discord") == "1";
    let (rows, guilds) = tokio::join!(db.get_group_summaries_for_user(user.id as i64), async {
        if discord {
            site.account_get::<Vec<DiscordManageableGuild>>("/api/v1/group/discord-guilds")
                .await
        } else {
            None
        }
    });
    let mut rows = rows
        .ok()?
        .into_iter()
        .map(UserGroupSummary::from)
        .collect::<Vec<_>>();
    rows.sort_by_cached_key(|row| (row.group.name.to_lowercase(), row.group.id));
    let needle = q.get("filter").trim();
    let find = needle.to_lowercase();
    let total = rows.len();
    if !find.is_empty() {
        rows.retain(|row| row.group.name.to_lowercase().contains(&find));
    }
    let page = q.page(rows.len(), 40);
    let shopping_lists_label = if is_en {
        "Shopping lists"
    } else {
        td_string!(locale, lists)
    };
    let new_group_label = if is_en {
        "New group"
    } else {
        td_string!(locale, groups_create_group)
    };
    let find_group_label = if is_en {
        "Find a group"
    } else {
        td_string!(locale, search)
    };
    let group_placeholder = if is_en {
        "Group name"
    } else {
        td_string!(locale, groups_new_group_placeholder)
    };
    let filter_btn = if is_en {
        "Filter"
    } else {
        td_string!(locale, analyzer_add_filter)
    };
    let clear_label = if is_en {
        "Clear"
    } else {
        td_string!(locale, clear_all)
    };
    let owner_badge = td_string!(locale, groups_owner);
    let create_group_btn = if is_en {
        "Create group"
    } else {
        td_string!(locale, groups_create_group)
    };
    let link_discord_label = if is_en {
        "Link a Discord server"
    } else {
        td_string!(locale, groups_create_from_discord)
    };
    let open_linked_label = if is_en {
        "Open linked group"
    } else {
        td_string!(locale, groups_open_group)
    };
    let create_from_server_btn = if is_en {
        "Create from server"
    } else {
        td_string!(locale, groups_create_from_discord)
    };
    let retry_label = if is_en {
        "Try again"
    } else {
        td_string!(locale, connected_regions_retry)
    };
    let empty_title = if is_en {
        "Trade together"
    } else {
        td_string!(locale, groups_empty_title)
    };
    let empty_body = if is_en {
        "Share lists with friends, a free company or selected Discord roles. Start a group below, or join one through an invitation."
    } else {
        td_string!(locale, groups_no_groups_found)
    };
    use ::topcoat::view::ViewExt;
    let cx = &Cx::new();
    let body = view! {
        <section id="tc-groups" class="tc-access">
            <div class="tc-title">
                <h1>(title)</h1>
                <nav class="tc-controls" aria-label="Group tools">
                    <a href="/list">(shopping_lists_label)</a>
                    <a href="#tc-new-group" class="tc-button">(new_group_label)</a>
                </nav>
            </div>
            if !status.is_empty(){<p class="tc-notice" role="status">(status)</p>}
            if total>0{
                <form class="tc-controls tc-lookup" method="get">
                    <label>(find_group_label)<input type="search" name="filter" maxlength="100" value=(needle) placeholder=(group_placeholder)></label>
                    <button>(filter_btn)</button>
                    if !needle.is_empty(){<a href="/groups">(clear_label)</a>}
                    <span class="tc-dim">(if is_en { format!("{} of {} groups", rows.len(), total) } else { format!("{} / {}", rows.len(), total) })</span>
                </form>
                <ul class="tc-cards tc-group-list">
                    for row in rows.iter().skip((page-1)*40).take(40){
                        <li>
                            <span class="tc-initial" aria-hidden="true">(initial(&row.group.name))</span>
                            <div>
                                <a href=(format!("/groups/{}",row.group.id))>(&row.group.name)</a>
                                <small>(member_count_label(locale, row.member_count)) if row.role_count>0{" · "(role_count_label(locale, row.role_count))}</small>
                                if let Some(source)=source_in(locale, &row.group){<small class=(if row.group.frozen_reason.is_some(){"tc-loss"}else{""})>(source)</small>}
                            </div>
                            if row.group.owner_id==user.id as i64{<span class="tc-tag">(owner_badge)</span>}
                        </li>
                    }
                </ul>
                if rows.is_empty(){<p class="tc-note">(if is_en { "No groups match this name. " } else { td_string!(locale, search_no_results) })" "<a href="/groups">(if is_en { "Clear filter" } else { clear_label })</a></p>}
                access_pages(locale:locale, query:q, page:page, count:rows.len())
            }else{
                (blank(
                    "BiGroupSolid",
                    empty_title,
                    empty_body,
                    "#tc-new-group",
                    new_group_label,
                ))
            }
            <section class="tc-preference" id="tc-new-group">
                <h2>(new_group_label)</h2>
                <form class="tc-controls" action=(ACTION) method="post">
                    <input type="hidden" name="viewer" value=(user.id)>
                    <label>(if is_en { "Group name" } else { td_string!(locale, endpoints_name_label) })<input name="name" placeholder=(if is_en { "Free company or static" } else { td_string!(locale, groups_new_group_placeholder) }) required="required" maxlength="100"></label>
                    <button name="action" value="create">(create_group_btn)</button>
                    if !discord{<a href="?discord=1#tc-new-group">(link_discord_label)</a>}
                </form>
                if discord{
                    <h3>(if is_en { "Discord servers you manage" } else { td_string!(locale, groups_create_from_discord) })</h3>
                    if is_en {
                        <p>"The Ultros bot must be in the server. "<a href="/bot">"Bot setup"</a></p>
                    } else {
                        <p>(td_string!(locale, groups_discord_picker_desc))" "<a href="/bot">(td_string!(locale, discord_bot))</a></p>
                    }
                    if let Some(available)=guilds{
                        if available.is_empty(){<p>(if is_en { "No eligible Discord servers were found." } else { td_string!(locale, groups_discord_no_guilds) })</p>}
                        <ul class="tc-roster">
                            for guild in available {
                                <li><strong>(&guild.name)</strong>
                                    if let Some(id)=guild.existing_group_id{
                                        <a href=(format!("/groups/{id}"))>(open_linked_label)</a>
                                    }else{
                                        <form class="tc-controls" action=(ACTION) method="post">
                                            <input type="hidden" name="viewer" value=(user.id)>
                                            <input type="hidden" name="person" value=(guild.id)>
                                            <button name="action" value="link">(create_from_server_btn)</button>
                                        </form>
                                    }
                                </li>
                            }
                        </ul>
                    }else{<p role="status">"Can’t reach Discord. "<a href="?discord=1#tc-new-group">(retry_label)</a></p>}
                }
            </section>
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(title.into(), description.into(), body))
}

fn member_count_label(locale: Locale, count: i64) -> String {
    if locale == Locale::en {
        plural(count, "member")
    } else {
        td_string!(locale, groups_member_count, count = count)
    }
}

fn role_count_label(locale: Locale, count: i64) -> String {
    if locale == Locale::en {
        plural(count, "role")
    } else {
        td_string!(locale, groups_role_count, count = count)
    }
}

fn plural(count: impl Into<i64>, noun: &str) -> String {
    let count = count.into();
    let s = if count == 1 { "" } else { "s" };
    format!("{} {noun}{s}", gil(count))
}

pub(super) fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .collect()
}

#[component]
async fn access_pages(
    cx: &Cx,
    locale: Locale,
    query: &Query,
    page: usize,
    count: usize,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let total_pages = count.div_ceil(40);
    Ok(view! {
        if count>40{
            <nav class="tc-pager" aria-label="Result pages">
                if page>1{<a href=(query.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                <span>(if is_en { format!("Page {page} of {total_pages}") } else { format!("{page} / {total_pages}") })</span>
                if page*40<count{<a href=(query.url(&[("page",&(page+1).to_string())]))>"Next →"</a>}
            </nav>
        }
    })
}

fn valid_token(token: &str) -> bool {
    (1..=128).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

// Following a link (including a crawler, prefetch, or a second account in
// the same browser) must not spend a limited use or enroll someone silently.
pub(super) async fn invite(
    site: &Site<'_>,
    user: Option<&UserData>,
    token: &str,
    list: bool,
) -> Option<Page> {
    if !valid_token(token) {
        return None;
    }
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let (title, action, label, back, body) = if list {
        (
            if is_en {
                "List invitation"
            } else {
                td_string!(locale, lists_accept_invite_heading)
            },
            "accept-list",
            if is_en {
                "Accept invitation"
            } else {
                td_string!(locale, lists_accept_invite_heading)
            },
            "/list",
            if is_en {
                "Join a shared shopping list. The owner chooses whether you can view or edit it."
            } else {
                td_string!(locale, lists_accept_invite_body)
            },
        )
    } else {
        (
            if is_en {
                "Group invitation"
            } else {
                td_string!(locale, groups_accept_invite_heading)
            },
            "accept-group",
            if is_en {
                "Join group"
            } else {
                td_string!(locale, groups_accept_invite_heading)
            },
            "/groups",
            if is_en {
                "Join a group to see the lists shared with its members."
            } else {
                td_string!(locale, groups_accept_invite_body)
            },
        )
    };
    let Some(user) = user else {
        return sign_in(site, title, body).await;
    };
    let status = message_in(locale, &site.query);
    let paused = list && ultros_server_core::lists_readonly::lists_readonly();
    let paused_msg = if is_en {
        "List changes are temporarily paused."
    } else {
        td_string!(locale, lists_paused_title)
    };
    let cancel_label = td_string!(locale, cancel);
    let content = markup! {
        <section class="tc-access tc-invitation">
            <div class="tc-title"><h1>(title)</h1></div>
            <p class="tc-note">(body)</p>
            if !status.is_empty(){<p role="status" class="tc-notice">(status)</p>}
            if paused{<p>(paused_msg)</p>}
            else{
                if is_en {
                    <p>"Signed in as "<strong>(&user.username)</strong>"."</p>
                } else {
                    <p>(td_string!(locale, plugin_guide_signed_in, name = &user.username))</p>
                }
                <form class="tc-controls" action=(ACTION) method="post">
                    <input type="hidden" name="viewer" value=(user.id)>
                    <input type="hidden" name="token" value=(token)>
                    <button name="action" value=(action)>(label)</button>
                    <a href=(back)>(cancel_label)</a>
                </form>
            }
        </section>
    };
    Some(site.page(title.into(), body.into(), content))
}

struct Invitation {
    token: String,
    permission: Option<ListPermission>,
    uses: i32,
    max_uses: Option<i32>,
}

#[component]
async fn invite_controls(
    cx: &Cx,
    locale: Locale,
    viewer: u64,
    id: i32,
    list: bool,
    links: Vec<Invitation>,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let prefix = if list {
        "/list/invite/"
    } else {
        "/group/invite/"
    };
    let kind = if list { "list" } else { "group" };
    let heading = if is_en {
        "Invite links"
    } else {
        td_string!(locale, groups_invite_links_heading)
    };
    let help = if is_en {
        "Anyone with the link can join. Set a use limit or leave it blank for unlimited uses."
    } else {
        td_string!(locale, groups_invite_help)
    };
    let limit_label = if is_en {
        "Use limit"
    } else {
        td_string!(locale, groups_invite_max_uses_placeholder)
    };
    let unlimited_placeholder = td_string!(locale, lists_invite_unlimited);
    let create_btn = if is_en {
        "Create link"
    } else {
        td_string!(locale, groups_invite_create_button)
    };
    let copy_btn = if is_en {
        "Copy link"
    } else {
        td_string!(locale, groups_invite_copy_link)
    };
    let revoke_btn = if is_en {
        "Revoke link"
    } else {
        td_string!(locale, groups_invite_delete)
    };
    Ok(view! {
        <section class="tc-preference" id="tc-invitations">
            <h2>(heading)</h2>
            <p>(help)</p>
            <form method="post" action=(ACTION) class="tc-controls">
                <input type="hidden" name="viewer" value=(viewer)>
                <input type="hidden" name="id" value=(id)>
                if list{ access_options(locale: locale) }
                <label>(limit_label)<input type="number" name="limit" min="1" max="2147483647" placeholder=(unlimited_placeholder)></label>
                <button name="action" value=(format!("invite-{kind}"))>(create_btn)</button>
            </form>
            if !links.is_empty(){
                <ul class="tc-roster tc-invites">
                    for link in links{
                        <li>
                            <div>
                                <strong>
                                    if let Some(level)=link.permission{(permission_in(locale, level))" · "}
                                    if let Some(limit)=link.max_uses{
                                        if is_en { (link.uses)" of "(limit)" uses" } else { (link.uses)" / "(limit) }
                                    }else if is_en {
                                        (plural(link.uses,"use"))", no limit"
                                    }else{
                                        (link.uses)" · "(unlimited_placeholder)
                                    }
                                </strong>
                                if link.max_uses.is_some_and(|n|link.uses>=n){<small class="tc-loss">"Limit reached. Nobody else can join with it."</small>}
                                <a class="tc-invite-link" href=(format!("{prefix}{}",link.token)) rel="noreferrer nofollow">(format!("{prefix}{}",link.token))</a>
                            </div>
                            <div class="tc-controls">
                                <button type="button" class="tc-copy-access" hidden="hidden">(copy_btn)</button>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label="More for this link"></summary>
                                    <div><form method="post" action=(ACTION)>
                                        <input type="hidden" name="viewer" value=(viewer)>
                                        <input type="hidden" name="id" value=(id)>
                                        <input type="hidden" name="token" value=(&link.token)>
                                        <button class="tc-revoke" name="action" value=(format!("revoke-{kind}"))>(revoke_btn)</button>
                                    </form></div>
                                </details>
                            </div>
                        </li>
                    }
                </ul>
                <p role="status" class="tc-copy-status"></p>
            }
        </section>
    })
}

#[component]
async fn access_options(cx: &Cx, locale: Locale) -> ::topcoat::Result<impl View> {
    let perm_label = td_string!(locale, online_permission);
    let read_label = td_string!(locale, permission_read);
    let write_label = td_string!(locale, permission_write);
    Ok(
        view! {<label>(perm_label)<select name="permission"><option value="read">(read_label)</option><option value="write">(write_label)</option></select></label>},
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_identifiers_are_one_plain_path_segment() {
        for token in [
            "",
            "..",
            "/admin",
            "x#frag",
            "?page",
            "%2f",
            "a b",
            &"x".repeat(129),
        ] {
            assert!(!valid_token(token));
        }
        assert!(valid_token("61b7b83a_Ab-C"));
    }
}
