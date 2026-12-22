//! Fetch sharing details only when an owner opens them. A shopping trip
//! does not need the user's groups, roles, tokens or member information.
use super::detail::identity;
use super::*;
use ultros_api_types::list::{ListInvite, ListSharedGroup, ListSharedRole, ListSharedUser};

struct Grant {
    title: String,
    kind: &'static str,
    key: &'static str,
    value: i64,
    permission: ListPermission,
}

pub(in crate::topcoat) async fn share(
    site: &Site<'_>,
    user: Option<&UserData>,
    raw: &str,
) -> Option<Page> {
    let id = raw.parse::<i32>().ok().filter(|id| *id > 0)?;
    let description = "Choose who can view or edit this list.";
    let Some(user) = user else {
        return sign_in(site, "List sharing", description).await;
    };
    let viewer = user.id;
    let db = &site.state.db;
    let Ok((list, _)) = db.get_list(id, viewer as i64).await else {
        return None;
    };
    if list.owner != viewer as i64 || ultros_server_core::lists_readonly::lists_readonly() {
        let content = markup! {
            <section class="tc-access"><h1>"List sharing unavailable"</h1>
                <p class="tc-note">"Only the list owner can change sharing, and list changes must be enabled."</p>
                <a href=(format!("/list/{id}"))>"Back to list"</a>
            </section>
        };
        return Some(site.page("List sharing".into(), description.into(), content));
    }
    let q = &site.query;
    let selected = q.get("group").parse::<i32>().ok().filter(|n| *n > 0);
    let shares_path = format!("/api/v1/list/{id}/shares");
    let (shared, invites, groups, roles) = tokio::join!(
        site.account_get::<(
            Vec<ListSharedUser>,
            Vec<ListSharedGroup>,
            Vec<ListSharedRole>
        )>(&shares_path),
        db.get_list_invites(id, viewer as i64),
        db.get_groups_for_user(viewer as i64),
        async { db.get_group_roles(selected?, viewer as i64).await.ok() }
    );
    let mut groups = groups.ok()?;
    groups.sort_by_cached_key(|g| (g.name.to_lowercase(), g.id));
    let groups = groups.as_slice();
    let linked = groups.iter().find(|g| Some(g.id) == selected);
    let roles = roles.map(|rows| rows.into_iter().map(GroupRole::from).collect::<Vec<_>>());
    let invites = invites
        .ok()?
        .into_iter()
        .map(ListInvite::from)
        .map(|link| Invitation {
            token: link.id,
            uses: link.uses,
            max_uses: link.max_uses,
            permission: Some(link.permission),
        })
        .collect::<Vec<_>>();
    let (people, teams, subsets) = shared?;
    let mut grants = people
        .into_iter()
        .map(|p| Grant {
            title: p.username,
            kind: "Person",
            key: "person",
            value: p.user_id,
            permission: p.permission,
        })
        .chain(teams.into_iter().map(|g| Grant {
            title: g.group_name,
            kind: "Group",
            key: "group",
            value: g.group_id.into(),
            permission: g.permission,
        }))
        .chain(subsets.into_iter().map(|r| Grant {
            title: format!("{} · {}", r.group_name, r.role_name),
            kind: "Role",
            key: "role",
            value: r.role_id.into(),
            permission: r.permission,
        }))
        .collect::<Vec<_>>();
    grants.sort_by_cached_key(|g| (g.kind, g.title.to_lowercase(), g.value));
    let status = message(q);
    use ::topcoat::view::ViewExt;
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-sharing" class="tc-access">
            <div class="tc-title">
                <div><a href=(format!("/list/{id}"))>"← "(&list.name)</a><h1>"Share list"</h1></div>
                <nav class="tc-controls" aria-label="Sharing tools"><a href="/groups">"Manage groups"</a><a href="#tc-invitations">"Invite links"</a></nav>
            </div>
            if !status.is_empty(){<p class="tc-notice" role="status">(status)</p>}
            <section id="tc-grants" class="tc-preference">
                <h2>"Who has access · "(grants.len())</h2>
                if grants.is_empty(){<p>"No direct shares yet. Add a person or a group, choose a role or send an invite link."</p>}
                else{
                    <p>"Removing a share keeps any other access granted through a group or role."</p>
                    <ul class="tc-roster">
                        for grant in &grants{
                            <li>
                                <div class="tc-person">
                                    <span class="tc-initial" aria-hidden="true">(initial(&grant.title))</span>
                                    <div><strong>(&grant.title)</strong><small>(grant.kind)</small></div>
                                </div>
                                <form class="tc-controls" method="post" action=(ACTION) data-quiet="true">
                                    identity(viewer:viewer,id:id)
                                    <input type="hidden" name=(grant.key) value=(grant.value)>
                                    <label><select name="permission" aria-label=(format!("Access for {}",grant.title))>
                                        <option value="read" selected=(grant.permission==ListPermission::Read)>"Can view"</option>
                                        <option value="write" selected=(grant.permission==ListPermission::Write)>"Can edit"</option>
                                    </select></label>
                                    <button name="action" value=(format!("share-{}",if grant.key=="person"{"user"}else{grant.key}))>"Save"</button>
                                    <details class="tc-menu" name="row-menu">
                                        <summary aria-label=(format!("More for {}",grant.title))></summary>
                                        <div><button class="tc-revoke" name="action" value=(format!("unshare-{}",if grant.key=="person"{"user"}else{grant.key}))>"Stop sharing"</button></div>
                                    </details>
                                </form>
                            </li>
                        }
                    </ul>
                }
            </section>
            <section class="tc-preference">
                <h2>"Share with a person"</h2>
                <form method="post" action=(ACTION) class="tc-controls">
                    identity(viewer:viewer,id:id)
                    <label>"Discord user ID"<input name="person" inputmode="numeric" pattern="[0-9]+" maxlength="19" required="required"></label>
                    access_options()
                    <button name="action" value="share-user">"Share with person"</button>
                </form>
            </section>
            <section class="tc-preference" id="tc-team">
                <div class="tc-title"><h2>"Share with a group or role"</h2><a href="/groups">"Manage groups"</a></div>
                if groups.is_empty(){<p><a href="/groups">"Create or join a group"</a>" to share this list with several people at once."</p>}
                else{
                    <form class="tc-controls" method="get" action=(format!("/list/{id}#tc-team"))>
                        <input type="hidden" name="share" value="1">
                        <label>"Group"<select name="group" required="required">
                            <option value="">"Choose group"</option>
                            for group in groups{
                                <option value=(group.id) selected=(Some(group.id)==selected)>(&group.name)</option>
                            }
                        </select></label>
                        <button>"Show options"</button>
                    </form>
                    if let Some(group)=linked{
                        <h3>(&group.name)</h3>
                        <form class="tc-controls" method="post" action=(ACTION)>
                            identity(viewer:viewer,id:id)
                            <input type="hidden" name="group" value=(group.id)>
                            access_options()
                            <button name="action" value="share-group">"Share with everyone in this group"</button>
                        </form>
                        if let Some(roles)=roles{
                            if roles.is_empty(){<p>"No roles yet. "<a href=(format!("/groups/{}?tab=roles",group.id))>"View roles"</a></p>}
                            else{
                                <form class="tc-controls" method="post" action=(ACTION)>
                                    identity(viewer:viewer,id:id)
                                    <label>"Only one role"<select name="role" required="required">
                                        <option value="">"Choose role"</option>
                                        for role in roles{
                                            <option value=(role.id)>(&role.name)" · "(role.member_count)" members"</option>
                                        }
                                    </select></label>
                                    access_options()
                                    <button name="action" value="share-role">"Share with role"</button>
                                </form>
                            }
                        }else{<p role="status">"Roles unavailable. Refresh to try again."</p>}
                    }
                }
            </section>
            invite_controls(viewer:viewer,id:id,list:true,links:invites)
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page("Share list".into(), description.into(), content))
}
