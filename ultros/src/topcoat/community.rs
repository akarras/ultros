//! Members, invitations and sharing. A screen can expose a privileged control
//! only after a server read. POST handlers use the original account APIs too.
use super::*;
use ::topcoat::{
    context::Cx,
    view::{View, component, view},
};
use ultros_api_types::{list::ListPermission, user::*};

pub(super) mod actions;
mod detail;
mod sharing;
pub(super) use detail::group;
pub(super) use sharing::share;

pub(super) const ACTION: &str = "/market-beta/access";

/// Where the members come from. A group somebody runs by hand needs no label.
fn source(group: &UserGroup) -> Option<&'static str> {
    if group.frozen_reason.is_some() {
        return Some("No longer synced");
    }
    match group.source {
        GroupSource::Manual => None,
        GroupSource::DiscordGuild => Some("Discord server"),
        GroupSource::DiscordGuildMirrored => Some("Mirrored from Discord"),
    }
}

fn permission(value: ListPermission) -> &'static str {
    match value {
        ListPermission::Write => "Can edit",
        ListPermission::Read => "Can view",
        ListPermission::Owner => "Owner",
        ListPermission::None => "No access",
    }
}

fn message(q: &Query) -> &'static str {
    match q.get("status") {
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
    }
}

async fn sign_in(site: &Site<'_>, title: &str, description: &str) -> Option<Page> {
    let next = form_urlencoded::Serializer::new(String::from("/login?"))
        .append_pair("next", site.path)
        .finish();
    let page = markup! {
        <section class="tc-access">
            <div class="tc-title"><h1>(title)</h1></div>
            (blank(
                "BiGroupSolid",
                "Trade together",
                description,
                &next,
                "Sign in with Discord",
            ))
        </section>
    };
    Some(site.page(title.into(), description.into(), page))
}

pub(super) async fn index(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let description = "Share lists with friends, a free company or selected Discord roles.";
    let Some(user) = user else {
        return sign_in(site, "Groups", description).await;
    };
    let q = &site.query;
    let status = message(q);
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
    use ::topcoat::view::ViewExt;
    let cx = &Cx::new();
    let body = view! {
        <section id="tc-groups" class="tc-access">
            <div class="tc-title">
                <h1>"Groups"</h1>
                <nav class="tc-controls" aria-label="Group tools">
                    <a href="/list">"Shopping lists"</a>
                    <a href="#tc-new-group" class="tc-button">"New group"</a>
                </nav>
            </div>
            if !status.is_empty(){<p class="tc-notice" role="status">(status)</p>}
            if total>0{
                <form class="tc-controls tc-lookup" method="get">
                    <label>"Find a group"<input type="search" name="filter" maxlength="100" value=(needle) placeholder="Group name"></label>
                    <button>"Filter"</button>
                    if !needle.is_empty(){<a href="/groups">"Clear"</a>}
                    <span class="tc-dim">(rows.len())" of "(total)" groups"</span>
                </form>
                <ul class="tc-cards tc-group-list">
                    for row in rows.iter().skip((page-1)*40).take(40){
                        <li>
                            <span class="tc-initial" aria-hidden="true">(initial(&row.group.name))</span>
                            <div>
                                <a href=(format!("/groups/{}",row.group.id))>(&row.group.name)</a>
                                <small>(plural(row.member_count,"member")) if row.role_count>0{" · "(plural(row.role_count,"role"))}</small>
                                if let Some(source)=source(&row.group){<small class=(if row.group.frozen_reason.is_some(){"tc-loss"}else{""})>(source)</small>}
                            </div>
                            if row.group.owner_id==user.id as i64{<span class="tc-tag">"Owner"</span>}
                        </li>
                    }
                </ul>
                if rows.is_empty(){<p class="tc-note">"No groups match this name. "<a href="/groups">"Clear filter"</a></p>}
                access_pages(query:q, page:page, count:rows.len())
            }else{
                (blank(
                    "BiGroupSolid",
                    "Trade together",
                    "Share lists with friends, a free company or selected Discord roles. Start a group below, or join one through an invitation.",
                    "#tc-new-group",
                    "New group",
                ))
            }
            <section class="tc-preference" id="tc-new-group">
                <h2>"New group"</h2>
                <form class="tc-controls" action=(ACTION) method="post">
                    <input type="hidden" name="viewer" value=(user.id)>
                    <label>"Group name"<input name="name" placeholder="Free company or static" required="required" maxlength="100"></label>
                    <button name="action" value="create">"Create group"</button>
                    if !discord{<a href="?discord=1#tc-new-group">"Link a Discord server"</a>}
                </form>
                if discord{
                    <h3>"Discord servers you manage"</h3>
                    <p>"The Ultros bot must be in the server. "<a href="/bot">"Bot setup"</a></p>
                    if let Some(available)=guilds{
                        if available.is_empty(){<p>"No eligible Discord servers were found."</p>}
                        <ul class="tc-roster">
                            for guild in available {
                                <li><strong>(&guild.name)</strong>
                                    if let Some(id)=guild.existing_group_id{
                                        <a href=(format!("/groups/{id}"))>"Open linked group"</a>
                                    }else{
                                        <form class="tc-controls" action=(ACTION) method="post">
                                            <input type="hidden" name="viewer" value=(user.id)>
                                            <input type="hidden" name="person" value=(guild.id)>
                                            <button name="action" value="link">"Create from server"</button>
                                        </form>
                                    }
                                </li>
                            }
                        </ul>
                    }else{<p role="status">"Can’t reach Discord. "<a href="?discord=1#tc-new-group">"Try again"</a></p>}
                }
            </section>
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page("Groups".into(), description.into(), body))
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
    query: &Query,
    page: usize,
    count: usize,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        if count>40{
            <nav class="tc-pager" aria-label="Result pages">
                if page>1{<a href=(query.url(&[("page",&(page-1).to_string())]))>"← Previous"</a>}
                <span>"Page "(page)" of "(count.div_ceil(40))</span>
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
    let (title, action, label, back, body) = if list {
        (
            "List invitation",
            "accept-list",
            "Accept invitation",
            "/list",
            "Join a shared shopping list. The owner chooses whether you can view or edit it.",
        )
    } else {
        (
            "Group invitation",
            "accept-group",
            "Join group",
            "/groups",
            "Join a group to see the lists shared with its members.",
        )
    };
    let Some(user) = user else {
        return sign_in(site, title, body).await;
    };
    let status = message(&site.query);
    let paused = list && ultros_server_core::lists_readonly::lists_readonly();
    let content = markup! {
        <section class="tc-access tc-invitation">
            <div class="tc-title"><h1>(title)</h1></div>
            <p class="tc-note">(body)</p>
            if !status.is_empty(){<p role="status" class="tc-notice">(status)</p>}
            if paused{<p>"List changes are temporarily paused."</p>}
            else{
                <p>"Signed in as "<strong>(&user.username)</strong>"."</p>
                <form class="tc-controls" action=(ACTION) method="post">
                    <input type="hidden" name="viewer" value=(user.id)>
                    <input type="hidden" name="token" value=(token)>
                    <button name="action" value=(action)>(label)</button>
                    <a href=(back)>"Cancel"</a>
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
    viewer: u64,
    id: i32,
    list: bool,
    links: Vec<Invitation>,
) -> ::topcoat::Result<impl View> {
    let prefix = if list {
        "/list/invite/"
    } else {
        "/group/invite/"
    };
    let kind = if list { "list" } else { "group" };
    Ok(view! {
        <section class="tc-preference" id="tc-invitations">
            <h2>"Invite links"</h2>
            <p>"Anyone with the link can join. Set a use limit or leave it blank for unlimited uses."</p>
            <form method="post" action=(ACTION) class="tc-controls">
                <input type="hidden" name="viewer" value=(viewer)>
                <input type="hidden" name="id" value=(id)>
                if list{ access_options() }
                <label>"Use limit"<input type="number" name="limit" min="1" max="2147483647" placeholder="Unlimited"></label>
                <button name="action" value=(format!("invite-{kind}"))>"Create link"</button>
            </form>
            if !links.is_empty(){
                <ul class="tc-roster tc-invites">
                    for link in links{
                        <li>
                            <div>
                                <strong>
                                    if let Some(level)=link.permission{(permission(level))" · "}
                                    if let Some(limit)=link.max_uses{(link.uses)" of "(limit)" uses"}else{(plural(link.uses,"use"))", no limit"}
                                </strong>
                                if link.max_uses.is_some_and(|n|link.uses>=n){<small class="tc-loss">"Limit reached. Nobody else can join with it."</small>}
                                <a class="tc-invite-link" href=(format!("{prefix}{}",link.token)) rel="noreferrer nofollow">(format!("{prefix}{}",link.token))</a>
                            </div>
                            <div class="tc-controls">
                                <button type="button" class="tc-copy-access" hidden="hidden">"Copy link"</button>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label="More for this link"></summary>
                                    <div><form method="post" action=(ACTION)>
                                        <input type="hidden" name="viewer" value=(viewer)>
                                        <input type="hidden" name="id" value=(id)>
                                        <input type="hidden" name="token" value=(&link.token)>
                                        <button class="tc-revoke" name="action" value=(format!("revoke-{kind}"))>"Revoke link"</button>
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
async fn access_options(cx: &Cx) -> ::topcoat::Result<impl View> {
    Ok(
        view! {<label>"Permission"<select name="permission"><option value="read">"Can view"</option><option value="write">"Can edit"</option></select></label>},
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
