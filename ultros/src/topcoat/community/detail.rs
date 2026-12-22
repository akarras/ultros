use super::*;
use crate::topcoat::controls::sync_notice;

fn role_source(role: &GroupRole) -> &'static str {
    match (role.source, role.sync_state) {
        (GroupRoleSource::Manual, _) => "Assigned by hand",
        (_, GroupRoleSyncState::Orphaned) => "Orphaned",
        _ => "Synced from Discord",
    }
}

pub(in crate::topcoat) async fn group(
    site: &Site<'_>,
    user: Option<&UserData>,
    raw: &str,
) -> Option<Page> {
    let id = raw.parse::<i32>().ok().filter(|id| *id > 0)?;
    let description = "Manage group members, Discord roles and invitations.";
    let Some(user) = user else {
        return sign_in(site, "Group details", description).await;
    };
    let viewer = user.id;
    let db = &site.state.db;
    let q = &site.query;
    let Ok((group, rows, count)) = db.get_group_detail(id, viewer as i64).await else {
        let body = markup! {
            <section class="tc-access"><h1>"Group unavailable"</h1>
                <p class="tc-note">"This group may have been removed, or this account may not have access."</p>
                <a href="/groups">"Back to my groups"</a>
            </section>
        };
        return Some(site.page("Group unavailable".into(), description.into(), body));
    };
    let group = UserGroup::from(group);
    let roles = rows.into_iter().map(GroupRole::from).collect::<Vec<_>>();
    let roles = roles.as_slice();
    let owner = group.owner_id == viewer as i64;
    let linked = group.guild_id.is_some() && group.frozen_reason.is_none();
    let latest = roles.iter().filter_map(|r| r.last_synced_at).max();
    let current = match q.get("tab") {
        "roles" => "roles",
        "invites" if owner => "invites",
        _ => "members",
    };
    let selected = roles
        .iter()
        .find(|role| Some(role.id) == q.get("role").parse::<i32>().ok());
    let search = q.get("find").trim();
    let filter = q.get("filter").trim();
    if search.len() > 400 || filter.len() > 400 {
        return None;
    }
    let editable = owner && selected.is_none_or(|r| r.source == GroupRoleSource::Manual);
    let lookup = current == "members" && editable && !search.is_empty();
    let imports = current == "roles" && linked && owner && q.get("discord") == "1";
    // Never call Discord on the default path. Only the selected section
    // loads its rows, and member roles are already part of the roster read.
    let (members, invites, hits, discord) = tokio::join!(
        async {
            if current != "members" {
                return Some(Vec::new());
            }
            Some(
                db.get_group_members(id, viewer as i64)
                    .await
                    .ok()?
                    .into_iter()
                    .map(UserGroupMember::from)
                    .collect::<Vec<_>>(),
            )
        },
        async {
            if current != "invites" {
                return Some(Vec::new());
            }
            Some(
                db.get_group_invites(id, viewer as i64)
                    .await
                    .ok()?
                    .into_iter()
                    .map(GroupInvite::from)
                    .map(|link| Invitation {
                        token: link.id,
                        uses: link.uses,
                        max_uses: link.max_uses,
                        permission: None,
                    })
                    .collect::<Vec<_>>(),
            )
        },
        async {
            if !lookup {
                return None;
            }
            let path =
                form_urlencoded::Serializer::new(format!("/api/v1/group/{id}/member-search?"))
                    .append_pair("q", search)
                    .finish();
            site.account_get::<Vec<GroupMemberSearchResult>>(&path)
                .await
        },
        async {
            if !imports {
                return None;
            }
            site.account_get::<Vec<DiscordGuildRole>>(&format!("/api/v1/group/{id}/discord-roles"))
                .await
        }
    );
    let mut members = members?;
    let invites = invites?;
    let can_leave = !owner
        && members
            .iter()
            .any(|m| m.user_id == viewer as i64 && m.source == GroupMemberSource::Manual);
    let status = message(q);
    members.sort_by_cached_key(|m| {
        (
            m.user_id != group.owner_id,
            m.username.to_lowercase(),
            m.user_id,
        )
    });
    use ::topcoat::view::ViewExt;
    let cx = &Cx::new();
    let group = &group;
    let body = view! {
        <section class="tc-access" id="tc-group" data-group=(id)>
            <div class="tc-title">
                <div><a href="/groups">"← Groups"</a>
                    <div class="tc-who"><span class="tc-initial" aria-hidden="true">(initial(&group.name))</span><h1>(&group.name)</h1></div>
                    <span class="tc-dim">if let Some(source)=source(group){(source)" · "} (if owner{"You own this group"}else{"Member"})
                        if linked{
                            " · "
                            if let Some(at)=latest{"Synced "(moment(at))}else{"Never synced"}
                        }
                    </span>
                </div>
                <div class="tc-controls">
                    if linked && owner{
                        <form action=(ACTION) method="post">
                            identity(viewer:viewer,id:id)
                            <button name="action" value="sync">"Sync now"</button>
                        </form>
                    }
                    <a href="/list">"Shopping lists"</a>
                    if can_leave{
                        <details class="tc-menu" name="row-menu">
                            <summary aria-label="More for this group"></summary>
                            <div><details>
                                <summary>"Leave group"</summary>
                                <form method="post" action=(ACTION)>
                                    identity(viewer:viewer,id:id)
                                    <button class="tc-revoke" name="action" value="leave">"Confirm leave"</button>
                                </form>
                            </details></div>
                        </details>
                    }
                </div>
            </div>
            if group.frozen_reason.is_some(){
                <p class="tc-warning">"No longer synced with Discord. The current members and roles are preserved. Discord changes won’t appear here."</p>
            }
            if q.get("status")=="sync" && linked && owner {
                sync_notice(viewer:viewer.to_string(),id:id,since:latest.map_or(0, |dt|dt.timestamp_micros()).to_string(),href:q.url(&[("status","")]),status:status)
            }else if !status.is_empty(){<p class="tc-notice" role="status">(status)</p>}
            <nav class="tc-tabs" aria-label="Group sections">
                <a href=(format!("/groups/{id}")) aria-current=((current=="members").to_string())>"Members · "(count)</a>
                <a href="?tab=roles" aria-current=((current=="roles").to_string())>"Roles · "(roles.len())</a>
                if owner{<a href="?tab=invites" aria-current=((current=="invites").to_string())>"Invite links"</a>}
            </nav>
            if current=="invites" {
                invite_controls(viewer:viewer, id:id, list:false, links:invites)
            }else if current=="roles"{
                group_roles(viewer:viewer,id:id,roles:roles,owner:owner,linked:linked,imports:imports,discord:discord)
            }else{
                roster(query:q,viewer:viewer,group:group,roles:roles,members:&members,selected:selected,hits:hits)
            }
            if owner{
                <details class="tc-danger-zone">
                    <summary>"Delete group"</summary>
                    <p>"This removes all members, roles and group access to shared lists. Type DELETE to confirm."</p>
                    <form method="post" action=(ACTION) class="tc-controls">
                        identity(viewer:viewer,id:id)
                        <label>"Confirmation"<input name="confirm" pattern="DELETE" required="required" autocomplete="off"></label>
                        <button class="tc-revoke" name="action" value="delete">"Delete group"</button>
                    </form>
                </details>
            }
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(group.name.clone(), description.into(), body))
}

#[component]
pub(super) async fn identity(cx: &Cx, viewer: u64, id: i32) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <input type="hidden" name="viewer" value=(viewer)>
        <input type="hidden" name="id" value=(id)>
    })
}

#[component]
async fn group_roles(
    cx: &Cx,
    viewer: u64,
    id: i32,
    roles: &[GroupRole],
    owner: bool,
    linked: bool,
    imports: bool,
    discord: Option<Vec<DiscordGuildRole>>,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        <section id="tc-roles">
            if owner{
                <form class="tc-controls tc-lookup" action=(ACTION) method="post">
                    identity(viewer:viewer,id:id)
                    <label>"Role name"<input name="name" placeholder="Crafters" required="required" maxlength="100"></label>
                    <button name="action" value="create-role">"Create role"</button>
                    if linked && !imports{<a href="?tab=roles&discord=1">"Import from Discord"</a>}
                </form>
                if imports{
                    <section class="tc-preference">
                        <div class="tc-title"><h2>"Discord roles"</h2><a href="?tab=roles">"Close"</a></div>
                        if let Some(rows)=discord{
                            if rows.is_empty(){<p>"No roles available to import."</p>}
                            <ul class="tc-roster">
                                for row in rows{
                                    <li>
                                        <strong>(&row.name)</strong>
                                        if row.existing_role_id.is_some(){<span class="tc-dim">"Already linked"</span>}
                                        else{
                                            <form method="post" action=(ACTION) class="tc-controls">
                                                identity(viewer:viewer,id:id)
                                                <input type="hidden" name="person" value=(row.id)>
                                                <button name="action" value="import-role">"Import role"</button>
                                            </form>
                                        }
                                    </li>
                                }
                            </ul>
                        }else{<p role="status">"Discord roles couldn’t be loaded. "<a href="?tab=roles&discord=1">"Try again"</a></p>}
                    </section>
                }
            }
            if roles.is_empty(){
                <p class="tc-note">"No roles yet. A role lets you share a shopping list with part of this group."</p>
            }
            <ul class="tc-roster">
                for role in roles{
                    <li>
                        <div>
                            <a href=(format!("?role={}",role.id))><strong>(&role.name)</strong></a>
                            <small>(role_source(role))" · "(plural(role.member_count,"member"))</small>
                        </div>
                        if owner{
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",role.name))></summary>
                                <div>
                                    <a href=(format!("?role={}",role.id))>"View members"</a>
                                    if role.source==GroupRoleSource::Manual{
                                        <form method="post" action=(ACTION)>
                                            identity(viewer:viewer,id:id)
                                            <input type="hidden" name="role" value=(role.id)>
                                            <label>"Name"<input name="name" maxlength="100" value=(&role.name) required="required"></label>
                                            <button name="action" value="rename-role">"Rename"</button>
                                        </form>
                                    }
                                    <details>
                                        <summary>"Delete role"</summary>
                                        <form method="post" action=(ACTION)>
                                            identity(viewer:viewer,id:id)
                                            <input type="hidden" name="role" value=(role.id)>
                                            <button class="tc-revoke" name="action" value="delete-role">"Confirm deletion"</button>
                                        </form>
                                    </details>
                                </div>
                            </details>
                        }
                    </li>
                }
            </ul>
        </section>
    })
}

#[component]
async fn roster(
    cx: &Cx,
    query: &Query,
    viewer: u64,
    group: &UserGroup,
    roles: &[GroupRole],
    members: &[UserGroupMember],
    selected: Option<&GroupRole>,
    hits: Option<Vec<GroupMemberSearchResult>>,
) -> ::topcoat::Result<impl View> {
    let id = group.id;
    let search = query.get("find").trim();
    let filter = query.get("filter").trim();
    let needle = filter.to_lowercase();
    let owner = viewer as i64 == group.owner_id;
    let editable = owner && selected.is_none_or(|r| r.source == GroupRoleSource::Manual);
    let membership =
        |member: &UserGroupMember| selected.is_none_or(|role| member.roles.contains(&role.id));
    let displayed = members
        .iter()
        .filter(|m| {
            membership(m)
                && (needle.is_empty()
                    || m.username.to_lowercase().contains(&needle)
                    || m.user_id.to_string() == filter)
        })
        .collect::<Vec<_>>();
    let page = query.page(displayed.len(), 40);
    let role_by_id = roles
        .iter()
        .map(|role| (role.id, role))
        .collect::<BTreeMap<_, _>>();
    let current = members
        .iter()
        .filter(|m| membership(m))
        .map(|m| m.user_id)
        .collect::<std::collections::BTreeSet<_>>();
    Ok(view! {
        <section id="tc-members">
            <form class="tc-controls tc-lookup" method="get">
                <label>"Filter members"<input type="search" value=(filter) placeholder="Name or Discord ID" name="filter" maxlength="100"></label>
                if !roles.is_empty(){
                    <label>"Role"<select name="role">
                        <option value="">"All roles"</option>
                        for role in roles{
                            <option selected=(selected.is_some_and(|r|r.id==role.id)) value=(role.id)>(&role.name)" · "(role.member_count)</option>
                        }
                    </select></label>
                }
                <button>"Filter"</button>
                if !filter.is_empty() || selected.is_some(){<a href=(format!("/groups/{id}"))>"Clear"</a>}
                if editable{<a href="#tc-add-member">"Add member"</a>}
            </form>
            if let Some(role)=selected{
                <div class="tc-title">
                    <h2>(&role.name)" · "(displayed.len())</h2>
                    if role.source==GroupRoleSource::DiscordRole{<span class="tc-dim">"Membership managed by Discord"</span>}
                </div>
            }
            if displayed.is_empty(){<p class="tc-note">"No matching members."</p>}
            <ul class="tc-roster">
                for member in displayed.iter().skip((page-1)*40).take(40){
                    <li data-person=(member.user_id)>
                        <div class="tc-person">
                            <span class="tc-initial" aria-hidden="true">(initial(&member.username))</span>
                            <div>
                                <strong title=(format!("Discord ID {}",member.user_id))>(&member.username) if member.user_id==viewer as i64{" (you)"}</strong>
                                if member.user_id==group.owner_id{<small>"Owner"</small>}
                                else if member.source==GroupMemberSource::Synced{<small>"From Discord"</small>}
                            </div>
                        </div>
                        if !member.roles.is_empty(){
                            <div class="tc-access-tags">
                                for role_id in &member.roles{
                                    if let Some(role)=role_by_id.get(role_id){<a href=(format!("?role={role_id}"))>(&role.name)</a>}
                                }
                            </div>
                        }
                        if editable && (selected.is_some()||(member.user_id!=group.owner_id && member.source==GroupMemberSource::Manual)){
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",member.username))></summary>
                                <div><form method="post" action=(ACTION)>
                                    identity(viewer:viewer,id:id)
                                    <input type="hidden" name="person" value=(member.user_id)>
                                    if let Some(role)=selected{
                                        <input type="hidden" name="role" value=(role.id)>
                                        <button class="tc-revoke" name="action" value="detach">"Remove from role"</button>
                                    }else{
                                        <button class="tc-revoke" name="action" value="remove">"Remove from group"</button>
                                    }
                                </form></div>
                            </details>
                        }
                    </li>
                }
            </ul>
            access_pages(query:query,page:page,count:displayed.len())
            if editable{
                <section class="tc-preference" id="tc-add-member">
                    <h2>"Add a member" if let Some(role)=selected{" to "(&role.name)}</h2>
                    if selected.is_some(){<p>"Adding someone to this role also adds them to the group."</p>}
                    <form class="tc-controls" method="get" action=(format!("/groups/{id}#tc-add-member"))>
                        if let Some(role)=selected{<input type="hidden" name="role" value=(role.id)>}
                        <label>(if group.guild_id.is_some()&&group.frozen_reason.is_none(){"Search this Discord server"}else{"Search Ultros users"})
                            <input type="search" name="find" value=(search) placeholder="Username" maxlength="100" required="required">
                        </label>
                        <button>"Find people"</button>
                        <a href="?tab=invites">"Use invite links"</a>
                    </form>
                    if !search.is_empty(){
                        if let Some(results)=hits{
                            if results.is_empty(){<p role="status">"No matching users. Try a shorter name or create an invitation."</p>}
                            <ul class="tc-roster">
                                for hit in results{
                                    <li>
                                        <div><strong>(&hit.display_name)</strong><small>(hit.user_id) if !hit.on_ultros{" · Hasn’t signed in yet"}</small></div>
                                        if current.contains(&hit.user_id){<span>"Already a member"</span>}
                                        else{
                                            <form method="post" action=(ACTION) class="tc-controls">
                                                identity(viewer:viewer,id:id)
                                                if let Some(role)=selected{<input type="hidden" name="role" value=(role.id)>}
                                                <input type="hidden" name="person" value=(hit.user_id)>
                                                <input type="hidden" name="name" value=(&hit.display_name)>
                                                <button name="action" value="add">"Add "<span class="tc-sr">(&hit.display_name)</span></button>
                                            </form>
                                        }
                                    </li>
                                }
                            </ul>
                        }else{<p role="status">"Search is temporarily unavailable."</p>}
                    }
                </section>
            }
        </section>
    })
}
