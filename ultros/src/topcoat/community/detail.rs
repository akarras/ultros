use super::*;
use crate::topcoat::controls::sync_notice;

fn linked_to_discord(group: &UserGroup) -> bool {
    group.guild_id.is_some() && group.frozen_reason.is_none()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncProgress {
    Waiting(SyncTarget),
    Complete,
}

fn sync_progress(status: &str, roles: &[GroupRole], latest: i64) -> Option<SyncProgress> {
    use SyncProgress::{Complete, Waiting};
    if status == "sync" {
        // Older redirects carried no baseline.
        return Some(Waiting(SyncTarget::Since(latest)));
    }
    let target = SyncTarget::parse_status(status)?;
    if matches!(target, SyncTarget::Import(_)) && !roles.iter().any(|role| target.tracks(role)) {
        return None;
    }
    Some(if roles.iter().any(|role| target.completed_by(role)) {
        Complete
    } else {
        Waiting(target)
    })
}

fn role_source_in(locale: Locale, role: &GroupRole) -> &'static str {
    let is_en = locale == Locale::en;
    match (role.source, role.sync_state) {
        (GroupRoleSource::Manual, _) => {
            if is_en {
                "Assigned by hand"
            } else {
                td_string!(locale, groups_roles_heading)
            }
        }
        (_, GroupRoleSyncState::Orphaned) => td_string!(locale, groups_role_orphaned),
        _ if role.last_synced_at.is_none() => td_string!(locale, groups_never_synced),
        _ => {
            if is_en {
                "Synced from Discord"
            } else {
                td_string!(locale, groups_role_synced)
            }
        }
    }
}

pub(in crate::topcoat) async fn group(
    site: &Site<'_>,
    user: Option<&UserData>,
    raw: &str,
) -> Option<Page> {
    let id = raw.parse::<i32>().ok().filter(|id| *id > 0)?;
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let description = if is_en {
        "Manage group members, Discord roles and invitations."
    } else {
        td_string!(locale, groups_detail_meta_desc)
    };
    let Some(user) = user else {
        let sign_in_title = if is_en {
            "Group details"
        } else {
            td_string!(locale, groups_page_heading)
        };
        return sign_in(site, sign_in_title, description).await;
    };
    let viewer = user.id;
    let db = &site.state.db;
    let q = &site.query;
    let Ok((group, rows, count, membership)) =
        db.get_group_detail_with_membership(id, viewer as i64).await
    else {
        let unavailable = if is_en {
            "Group unavailable"
        } else {
            td_string!(locale, error)
        };
        let back_link = if is_en {
            "Back to my groups"
        } else {
            td_string!(locale, groups_back_to_groups_link)
        };
        let body = markup! {
            <section class="tc-access"><h1>(unavailable)</h1>
                <p class="tc-note">"This group may have been removed, or this account may not have access."</p>
                <a href=(q.nav("/groups"))>(back_link)</a>
            </section>
        };
        return Some(site.page(unavailable.into(), description.into(), body));
    };
    let group = UserGroup::from(group);
    let roles = rows.into_iter().map(GroupRole::from).collect::<Vec<_>>();
    let roles = roles.as_slice();
    let owner = group.owner_id == viewer as i64;
    let linked = linked_to_discord(&group);
    let latest = roles.iter().filter_map(|r| r.last_synced_at).max();
    let sync = if owner && linked {
        sync_progress(
            q.get("status"),
            roles,
            latest.map_or(0, |at| at.timestamp_micros()),
        )
    } else {
        None
    };
    let current = match q.get("tab") {
        "roles" => "roles",
        "invites" if owner => "invites",
        _ => "members",
    };
    let selected = roles
        .iter()
        .find(|role| Some(role.id) == q.get("role").parse::<i32>().ok());
    // A role can be deleted in another tab. Never widen a role operation
    // to the entire group when returning from a search or a failed edit.
    if current == "members" && !q.get("role").is_empty() && selected.is_none() {
        let unavailable = if is_en {
            "Role unavailable"
        } else {
            td_string!(locale, error)
        };
        let back = td_string!(locale, groups_roles_heading);
        let body = markup! {
            <section class="tc-access"><h1>(unavailable)</h1>
                <a href=(q.nav("?tab=roles"))>(back)</a>
            </section>
        };
        return Some(site.page(unavailable.into(), description.into(), body));
    }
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
    let can_leave = !owner && membership == Some(GroupMemberSource::Manual);
    let (status, poll) = match sync {
        Some(SyncProgress::Waiting(SyncTarget::Since(since))) => (
            td_string!(locale, groups_sync_started),
            Some(since.to_string()),
        ),
        Some(SyncProgress::Waiting(SyncTarget::Import(role))) => (
            td_string!(locale, groups_role_imported),
            Some(format!("import.{role}")),
        ),
        Some(SyncProgress::Complete) => (td_string!(locale, groups_badge_synced), None),
        None => (message_in(locale, q), None),
    };
    members.sort_by_cached_key(|m| {
        (
            m.user_id != group.owner_id,
            m.username.to_lowercase(),
            m.user_id,
        )
    });
    let back_groups = if is_en {
        "← Groups".to_owned()
    } else {
        format!("← {}", td_string!(locale, groups))
    };
    let owner_note = if is_en {
        "You own this group"
    } else {
        td_string!(locale, groups_owner)
    };
    let member_note = if is_en {
        "Member"
    } else {
        td_string!(locale, groups_members_heading)
    };
    let synced_prefix = if is_en {
        "Synced "
    } else {
        td_string!(locale, groups_last_synced)
    };
    let never_synced = td_string!(locale, groups_never_synced);
    let sync_now = td_string!(locale, groups_sync_now);
    let shopping_lists_label = if is_en {
        "Shopping lists"
    } else {
        td_string!(locale, lists)
    };
    let leave_group = if is_en {
        "Leave group"
    } else {
        td_string!(locale, groups_leave_group)
    };
    let confirm_leave = if is_en {
        "Confirm leave"
    } else {
        td_string!(locale, groups_leave_group)
    };
    let frozen_warning = if is_en {
        "No longer synced with Discord. The current members and roles are preserved. Discord changes won’t appear here.".to_owned()
    } else {
        format!(
            "{} — {}",
            td_string!(locale, groups_frozen_heading),
            td_string!(locale, groups_frozen_body)
        )
    };
    let members_tab = td_string!(locale, groups_members_heading);
    let roles_tab = td_string!(locale, groups_roles_heading);
    let invites_tab = if is_en {
        "Invite links"
    } else {
        td_string!(locale, groups_invite_links_heading)
    };
    let delete_group = if is_en {
        "Delete group"
    } else {
        td_string!(locale, groups_delete_group)
    };
    let confirm_input_label = if is_en {
        "Confirmation".to_owned()
    } else {
        format!(
            "{} (DELETE)",
            td_string!(locale, groups_delete_group_confirm)
        )
    };
    use ::topcoat::view::ViewExt;
    let cx = &Cx::new();
    let group = &group;
    let body = view! {
        <section class="tc-access" id="tc-group" data-group=(id)>
            <div class="tc-title">
                <div><a href=(q.nav("/groups"))>(&back_groups)</a>
                    <div class="tc-who"><span class="tc-initial" aria-hidden="true">(initial(&group.name))</span><h1>(&group.name)</h1></div>
                    <span class="tc-dim">if let Some(source)=source_in(locale, group){(source)" · "} (if owner{owner_note}else{member_note})
                        if linked{
                            " · "
                            if let Some(at)=latest{(synced_prefix)(if is_en { "" } else { " " })(moment_in(locale, at))}else{(never_synced)}
                        }
                    </span>
                </div>
                <div class="tc-controls">
                    if linked && owner{
                        <form action=(ACTION) method="post">
                            identity(q:q,viewer:viewer,id:id)
                            <button name="action" value="sync">(sync_now)</button>
                        </form>
                    }
                    <a href=(q.nav("/list"))>(shopping_lists_label)</a>
                    if can_leave{
                        <details class="tc-menu" name="row-menu">
                            <summary aria-label="More for this group"></summary>
                            <div><details>
                                <summary>(leave_group)</summary>
                                <form method="post" action=(ACTION)>
                                    identity(q:q,viewer:viewer,id:id)
                                    <button class="tc-revoke" name="action" value="leave">(confirm_leave)</button>
                                </form>
                            </details></div>
                        </details>
                    }
                </div>
            </div>
            if group.frozen_reason.is_some(){
                <p class="tc-warning">(&frozen_warning)</p>
            }
            if let Some(since)=poll {
                sync_notice(viewer:viewer.to_string(),id:id,since:since,href:q.url(&[("status","")]),status:status)
            }else if sync==Some(SyncProgress::Complete){
                <p class="tc-notice" role="status" id="tc-sync" data-done="true">(status)</p>
            }else if !status.is_empty(){<p class="tc-notice" role="status">(status)</p>}
            <nav class="tc-tabs" aria-label="Group sections">
                <a href=(q.nav(format!("/groups/{id}"))) aria-current=((current=="members").to_string())>(members_tab)" · "(count)</a>
                <a href=(q.nav("?tab=roles")) aria-current=((current=="roles").to_string())>(roles_tab)" · "(roles.len())</a>
                if owner{<a href=(q.nav("?tab=invites")) aria-current=((current=="invites").to_string())>(invites_tab)</a>}
            </nav>
            if current=="invites" {
                invite_controls(q:q,locale:locale, viewer:viewer, id:id, list:false, links:invites)
            }else if current=="roles"{
                group_roles(q:q,locale:locale,viewer:viewer,id:id,roles:roles,owner:owner,linked:linked,imports:imports,discord:discord)
            }else{
                roster(locale:locale,query:q,viewer:viewer,group:group,roles:roles,members:&members,selected:selected,hits:hits)
            }
            if owner{
                <details class="tc-danger-zone">
                    <summary>(delete_group)</summary>
                    <p>"This removes all members, roles and group access to shared lists. Type DELETE to confirm."</p>
                    <form method="post" action=(ACTION) class="tc-controls">
                        identity(q:q,viewer:viewer,id:id)
                        <label>(&confirm_input_label)<input name="confirm" pattern="DELETE" required="required" autocomplete="off"></label>
                        <button class="tc-revoke" name="action" value="delete">(delete_group)</button>
                    </form>
                </details>
            }
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(group.name.clone(), description.into(), body))
}

#[component]
pub(super) async fn identity(
    cx: &Cx,
    q: &Query,
    viewer: u64,
    id: i32,
) -> ::topcoat::Result<impl View> {
    Ok(view! {
        (q.lang_field())
        <input type="hidden" name="viewer" value=(viewer)>
        <input type="hidden" name="id" value=(id)>
    })
}

#[component]
async fn group_roles(
    cx: &Cx,
    q: &Query,
    locale: Locale,
    viewer: u64,
    id: i32,
    roles: &[GroupRole],
    owner: bool,
    linked: bool,
    imports: bool,
    discord: Option<Vec<DiscordGuildRole>>,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
    let role_name_label = td_string!(locale, groups_role_name_placeholder);
    let create_role_btn = td_string!(locale, groups_role_create);
    let import_discord = td_string!(locale, groups_role_import);
    let close_label = td_string!(locale, close);
    let no_import_roles = if is_en {
        "No roles available to import."
    } else {
        td_string!(locale, groups_role_import_empty)
    };
    let already_linked = if is_en {
        "Already linked"
    } else {
        td_string!(locale, groups_role_import_taken)
    };
    let import_role_btn = if is_en {
        "Import role"
    } else {
        td_string!(locale, groups_role_import)
    };
    let retry_label = if is_en {
        "Try again"
    } else {
        td_string!(locale, connected_regions_retry)
    };
    let no_roles_msg = if is_en {
        "No roles yet. A role lets you share a shopping list with part of this group."
    } else {
        td_string!(locale, groups_role_none)
    };
    let view_members = if is_en {
        "View members"
    } else {
        td_string!(locale, groups_role_show_members)
    };
    let name_label = td_string!(locale, endpoints_name_label);
    let rename_btn = if is_en {
        "Rename"
    } else {
        td_string!(locale, groups_role_rename)
    };
    let delete_role = td_string!(locale, groups_role_delete);
    let confirm_delete = if is_en {
        "Confirm deletion"
    } else {
        td_string!(locale, groups_role_delete_confirm)
    };
    Ok(view! {
        <section id="tc-roles">
            if owner{
                <form class="tc-controls tc-lookup" action=(ACTION) method="post">
                    identity(q:q,viewer:viewer,id:id)
                    <label>(role_name_label)<input name="name" placeholder=(if is_en { "Crafters" } else { role_name_label }) required="required"></label>
                    <button name="action" value="create-role">(create_role_btn)</button>
                    if linked && !imports{<a href=(q.nav("?tab=roles&discord=1"))>(import_discord)</a>}
                </form>
                if imports{
                    <section class="tc-preference">
                        <div class="tc-title"><h2>(if is_en { "Discord roles" } else { import_discord })</h2><a href=(q.nav("?tab=roles"))>(close_label)</a></div>
                        if let Some(rows)=discord{
                            if rows.is_empty(){<p>(no_import_roles)</p>}
                            <ul class="tc-roster">
                                for row in rows{
                                    <li>
                                        <strong>(&row.name)</strong>
                                        if row.existing_role_id.is_some(){<span class="tc-dim">(already_linked)</span>}
                                        else{
                                            <form method="post" action=(ACTION) class="tc-controls">
                                                identity(q:q,viewer:viewer,id:id)
                                                <input type="hidden" name="person" value=(row.id)>
                                                <button name="action" value="import-role">(import_role_btn)</button>
                                            </form>
                                        }
                                    </li>
                                }
                            </ul>
                        }else{<p role="status">"Discord roles couldn’t be loaded. "<a href=(q.nav("?tab=roles&discord=1"))>(retry_label)</a></p>}
                    </section>
                }
            }
            if roles.is_empty(){
                <p class="tc-note">(no_roles_msg)</p>
            }
            <ul class="tc-roster">
                for role in roles{
                    <li>
                        <div>
                            <a href=(q.nav(format!("?role={}",role.id)))><strong>(&role.name)</strong></a>
                            <small>(role_source_in(locale, role))" · "(member_count_label(locale, role.member_count))</small>
                        </div>
                        if owner{
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",role.name))></summary>
                                <div>
                                    <a href=(q.nav(format!("?role={}",role.id)))>(view_members)</a>
                                    <form method="post" action=(ACTION)>
                                        identity(q:q,viewer:viewer,id:id)
                                        <input type="hidden" name="role" value=(role.id)>
                                        <label>(name_label)<input name="name" value=(&role.name) required="required"></label>
                                        <button name="action" value="rename-role">(rename_btn)</button>
                                    </form>
                                    <details>
                                        <summary>(delete_role)</summary>
                                        <form method="post" action=(ACTION)>
                                            identity(q:q,viewer:viewer,id:id)
                                            <input type="hidden" name="role" value=(role.id)>
                                            <button class="tc-revoke" name="action" value="delete-role">(confirm_delete)</button>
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
    locale: Locale,
    query: &Query,
    viewer: u64,
    group: &UserGroup,
    roles: &[GroupRole],
    members: &[UserGroupMember],
    selected: Option<&GroupRole>,
    hits: Option<Vec<GroupMemberSearchResult>>,
) -> ::topcoat::Result<impl View> {
    let is_en = locale == Locale::en;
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
    // Re-adding a synced member to the group keeps them when Discord drops
    // their role. Adding to a manual role is a separate, role-only action.
    let linked = linked_to_discord(group);
    let current = members
        .iter()
        .filter(|m| match selected {
            Some(role) => m.roles.contains(&role.id),
            None => !linked || m.user_id == group.owner_id || m.source == GroupMemberSource::Manual,
        })
        .map(|m| m.user_id)
        .collect::<std::collections::BTreeSet<_>>();
    let filter_members = if is_en {
        "Filter members"
    } else {
        td_string!(locale, search)
    };
    let filter_placeholder = if is_en {
        "Name or Discord ID"
    } else {
        td_string!(locale, groups_member_search_placeholder)
    };
    let role_label = if is_en {
        "Role"
    } else {
        td_string!(locale, groups_roles_heading)
    };
    let all_roles = if is_en {
        "All roles"
    } else {
        td_string!(locale, chart_filter_all)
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
    let add_member_link = if is_en {
        "Add member"
    } else {
        td_string!(locale, groups_member_search_label)
    };
    let managed_discord = if is_en {
        "Membership managed by Discord"
    } else {
        td_string!(locale, groups_role_read_only)
    };
    let no_members_msg = if is_en {
        "No matching members."
    } else {
        td_string!(locale, groups_no_members)
    };
    let owner_label = td_string!(locale, groups_owner);
    let from_discord = if is_en {
        "From Discord"
    } else {
        td_string!(locale, groups_managed_by_discord)
    };
    let remove_from_role = td_string!(locale, groups_remove_from_role);
    let remove_from_group = if is_en {
        "Remove from group"
    } else {
        td_string!(locale, groups_remove_member)
    };
    let add_a_member = td_string!(locale, groups_member_search_label);
    let search_people_label = if linked {
        if is_en {
            "Search this Discord server"
        } else {
            td_string!(locale, groups_member_search_placeholder)
        }
    } else if is_en {
        "Search Ultros users"
    } else {
        td_string!(locale, groups_member_search_placeholder)
    };
    let find_people_btn = if is_en {
        "Find people"
    } else {
        td_string!(locale, search)
    };
    let use_invites_link = if is_en {
        "Use invite links"
    } else {
        td_string!(locale, groups_invite_links_heading)
    };
    let no_search_users = if is_en {
        "No matching users. Try a shorter name or create an invitation."
    } else {
        td_string!(locale, groups_member_search_empty)
    };
    let not_on_ultros = if is_en {
        "Hasn’t signed in yet"
    } else {
        td_string!(locale, groups_member_not_on_ultros)
    };
    let add_verb = td_string!(locale, lists_workspace_add);
    Ok(view! {
        <section id="tc-members">
            <form class="tc-controls tc-lookup" method="get">
                (query.lang_field())
                <label>(filter_members)<input type="search" value=(filter) placeholder=(filter_placeholder) name="filter" maxlength="100"></label>
                if !roles.is_empty(){
                    <label>(role_label)<select name="role">
                        <option value="">(all_roles)</option>
                        for role in roles{
                            <option selected=(selected.is_some_and(|r|r.id==role.id)) value=(role.id)>(&role.name)" · "(role.member_count)</option>
                        }
                    </select></label>
                }
                <button>(filter_btn)</button>
                if !filter.is_empty() || selected.is_some(){<a href=(query.nav(format!("/groups/{id}")))>(clear_label)</a>}
                if editable{<a href="#tc-add-member">(add_member_link)</a>}
            </form>
            if let Some(role)=selected{
                <div class="tc-title">
                    <h2>(&role.name)" · "(displayed.len())</h2>
                    if role.source==GroupRoleSource::DiscordRole{<span class="tc-dim">(managed_discord)</span>}
                </div>
            }
            if displayed.is_empty(){<p class="tc-note">(no_members_msg)</p>}
            <ul class="tc-roster">
                for member in displayed.iter().skip((page-1)*40).take(40){
                    <li data-person=(member.user_id)>
                        <div class="tc-person">
                            <span class="tc-initial" aria-hidden="true">(initial(&member.username))</span>
                            <div>
                                <strong title=(format!("Discord ID {}",member.user_id))>(&member.username) if member.user_id==viewer as i64 && is_en{" (you)"}</strong>
                                if member.user_id==group.owner_id{<small>(owner_label)</small>}
                                else if member.source==GroupMemberSource::Synced{<small>(from_discord)</small>}
                            </div>
                        </div>
                        if !member.roles.is_empty(){
                            <div class="tc-access-tags">
                                for role_id in &member.roles{
                                    if let Some(role)=role_by_id.get(role_id){<a href=(query.nav(format!("?role={role_id}")))>(&role.name)</a>}
                                }
                            </div>
                        }
                        if editable && (selected.is_some()||(member.user_id!=group.owner_id && member.source==GroupMemberSource::Manual)){
                            <details class="tc-menu" name="row-menu">
                                <summary aria-label=(format!("More for {}",member.username))></summary>
                                <div><form method="post" action=(ACTION)>
                                    identity(q:query,viewer:viewer,id:id)
                                    <input type="hidden" name="person" value=(member.user_id)>
                                    if let Some(role)=selected{
                                        <input type="hidden" name="role" value=(role.id)>
                                        <button class="tc-revoke" name="action" value="detach">(remove_from_role)</button>
                                    }else{
                                        <button class="tc-revoke" name="action" value="remove">(remove_from_group)</button>
                                    }
                                </form></div>
                            </details>
                        }
                    </li>
                }
            </ul>
            access_pages(locale:locale,query:query,page:page,count:displayed.len())
            if editable{
                <section class="tc-preference" id="tc-add-member">
                    <h2>(add_a_member) if let Some(role)=selected{if is_en { " to " } else { " · " }(&role.name)}</h2>
                    if selected.is_some() && is_en {<p>"Adding someone to this role also adds them to the group."</p>}
                    <form class="tc-controls" method="get" action=(format!("/groups/{id}#tc-add-member"))>
                        (query.lang_field())
                        if let Some(role)=selected{<input type="hidden" name="role" value=(role.id)>}
                        <label>(search_people_label)
                            <input type="search" name="find" value=(search) placeholder=(if is_en { "Username" } else { filter_placeholder }) maxlength="100" required="required">
                        </label>
                        <button>(find_people_btn)</button>
                        <a href=(query.nav("?tab=invites"))>(use_invites_link)</a>
                    </form>
                    if !search.is_empty(){
                        if let Some(results)=hits{
                            if results.is_empty(){<p role="status">(no_search_users)</p>}
                            <ul class="tc-roster">
                                for hit in results{
                                    <li>
                                        <div><strong>(&hit.display_name)</strong><small>(hit.user_id) if !hit.on_ultros{" · "(not_on_ultros)}</small></div>
                                        if current.contains(&hit.user_id){<span>"Already a member"</span>}
                                        else{
                                            <form method="post" action=(ACTION) class="tc-controls">
                                                identity(q:query,viewer:viewer,id:id)
                                                if let Some(role)=selected{<input type="hidden" name="role" value=(role.id)>}
                                                <input type="hidden" name="person" value=(hit.user_id)>
                                                <input type="hidden" name="name" value=(&hit.display_name)>
                                                <button name="action" value="add">(add_verb)" "<span class="tc-sr">(&hit.display_name)</span></button>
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

#[cfg(test)]
mod tests {
    use super::*;
    use ::topcoat::view::ViewExt;
    use SyncProgress::{Complete, Waiting};
    use SyncTarget::{Import, Since};
    use chrono::DateTime;

    #[test]
    fn sync_redirect_preserves_the_pre_trigger_time_even_if_the_worker_finishes_first() {
        for since in [0, 1_800_000_000_123_456] {
            let response = GroupSyncResponse {
                status: GroupSyncStatus::Ran,
                last_synced_at: (since != 0)
                    .then(|| DateTime::from_timestamp_micros(since).unwrap()),
            };
            let mut roles = [role(5, GroupRoleSource::DiscordRole)];
            roles[0].last_synced_at = response.last_synced_at;
            let url = actions::sync_redirect(7, response);
            let query = Query::parse(&url.parse().unwrap());
            assert_eq!(query.get("tab"), "roles");
            let status = query.get("status");
            assert_eq!(
                sync_progress(status, &roles, since),
                Some(Waiting(Since(since)))
            );
            let target = SyncTarget::parse_poll(status).unwrap();
            assert_eq!(SyncTarget::parse_poll(&since.to_string()), Some(target));
            assert!(!target.completed_by(&roles[0]));
            roles[0].last_synced_at = DateTime::from_timestamp_micros(since + 1);
            assert_eq!(sync_progress(status, &roles, since + 1), Some(Complete));
            assert!(target.completed_by(&roles[0]));
            assert_eq!(query.url(&[("status", "")]), "?tab=roles");
        }
        let recent = GroupSyncResponse {
            status: GroupSyncStatus::RecentlySynced,
            last_synced_at: None,
        };
        assert_eq!(
            actions::sync_redirect(7, recent),
            "/groups/7?tab=roles&status=recent"
        );
        assert_eq!(sync_progress("recent", &[], 10), None);
        assert_eq!(sync_progress("sync", &[], 10), Some(Waiting(Since(10))));
        assert_eq!(sync_progress("sync.-1", &[], 10), None);
        assert_eq!(sync_progress("sync.bad", &[], 10), None);
    }

    fn role(id: i32, source: GroupRoleSource) -> GroupRole {
        GroupRole {
            id,
            group_id: 7,
            name: format!("Role {id}"),
            source,
            discord_role_id: (source == GroupRoleSource::DiscordRole).then_some(99),
            sync_state: GroupRoleSyncState::Synced,
            last_synced_at: None,
            position: 0,
            member_count: 1,
        }
    }

    #[test]
    fn an_import_waits_for_its_own_role_on_redirect_and_on_every_poll() {
        let mut roles = [
            role(5, GroupRoleSource::DiscordRole),
            role(6, GroupRoleSource::DiscordRole),
        ];
        roles[0].last_synced_at = DateTime::from_timestamp_micros(10);
        assert_eq!(role_source_in(Locale::en, &roles[1]), "Never synced");
        assert_eq!(
            sync_progress("import.6", &roles, 10),
            Some(Waiting(Import(6)))
        );
        let target = SyncTarget::parse_poll("import.6").unwrap();
        roles[0].last_synced_at = DateTime::from_timestamp_micros(11);
        assert!(!roles.iter().any(|role| target.completed_by(role)));
        roles[1].last_synced_at = DateTime::from_timestamp_micros(12);
        assert_eq!(role_source_in(Locale::en, &roles[1]), "Synced from Discord");
        assert_eq!(sync_progress("import.6", &roles, 12), Some(Complete));
        assert!(target.completed_by(&roles[1]));
        assert_eq!(sync_progress("import.7", &roles, 12), None);
        roles[1].sync_state = GroupRoleSyncState::Orphaned;
        assert_eq!(sync_progress("import.6", &roles, 12), None);
        assert!(!target.completed_by(&roles[1]));
        assert!(!Since(11).completed_by(&roles[1]));
        roles[1].source = GroupRoleSource::Manual;
        roles[1].sync_state = GroupRoleSyncState::Synced;
        assert!(!target.completed_by(&roles[1]));
        for token in ["import.-1", "import.0", "import.x", "sync.-1", "-1", ""] {
            assert_eq!(SyncTarget::parse_poll(token), None);
        }
    }

    #[tokio::test]
    async fn role_forms_allow_one_hundred_unicode_characters_and_keep_the_locale() {
        let name = format!("{}🌱", "a".repeat(99));
        assert_eq!(name.encode_utf16().count(), 101);
        let mut roles = [role(5, GroupRoleSource::Manual)];
        roles[0].name = name.clone();
        let query = Query::parse(&"/groups/7?tab=roles&lang=fr".parse().unwrap());
        let cx = &Cx::new();
        let html = view! {
            group_roles(q:&query,locale:Locale::fr,viewer:1u64,id:7,roles:roles.as_slice(),owner:true,linked:false,imports:false,discord:None)
        }.single().await.unwrap().render(cx);
        for action in ["create-role", "rename-role"] {
            let form = html
                .split("<form ")
                .filter_map(|part| part.split_once("</form>"))
                .map(|(form, _)| form)
                .find(|form| form.contains(&format!(r#"value="{action}""#)))
                .unwrap();
            assert!(form.contains(r#"name="lang" value="fr""#));
            assert!(form.contains(r#"name="name""#));
            assert!(form.contains("required"));
            assert!(!form.contains("maxlength"));
        }
        assert!(html.contains(&format!(r#"value="{name}""#)));
    }

    #[tokio::test]
    async fn only_owners_can_rename_synced_and_orphaned_discord_roles() {
        let mut roles = [
            role(5, GroupRoleSource::DiscordRole),
            role(6, GroupRoleSource::DiscordRole),
        ];
        roles[1].sync_state = GroupRoleSyncState::Orphaned;
        let roles = roles.as_slice();
        for owner in [true, false] {
            let cx = &Cx::new();
            let viewer = if owner { 1u64 } else { 2 };
            let query = Query::parse(&"/groups/7?tab=roles&lang=fr".parse().unwrap());
            let html = view! {
                group_roles(q:&query,locale:Locale::en,viewer:viewer,id:7,roles:roles,owner:owner,linked:true,imports:false,discord:None)
            }.single().await.unwrap().render(cx);
            let expected = if owner { 2 } else { 0 };
            assert!(html.replace("&amp;", "&").contains("?role=5&lang=fr"));
            assert_eq!(html.matches(r#"value="rename-role""#).count(), expected);
            assert_eq!(html.matches(r#"value="delete-role""#).count(), expected);
        }
    }

    async fn render_roster(viewer: u64, selected: Option<i32>, frozen: bool) -> String {
        let group = UserGroup {
            id: 7,
            name: "Raiders".into(),
            owner_id: 1,
            guild_id: Some(42),
            guild_icon_url: None,
            source: GroupSource::DiscordGuildMirrored,
            frozen_reason: frozen.then(|| "bot_removed".into()),
        };
        let roles = &[
            role(5, GroupRoleSource::Manual),
            role(6, GroupRoleSource::DiscordRole),
        ];
        let selected = roles.iter().find(|role| Some(role.id) == selected);
        let members = [
            (1, GroupMemberSource::Manual, vec![]),
            (2, GroupMemberSource::Synced, vec![5, 6]),
            (3, GroupMemberSource::Manual, vec![]),
        ]
        .map(|(user_id, source, roles)| UserGroupMember {
            group_id: group.id,
            user_id,
            username: format!("Player {user_id}"),
            source,
            roles,
        });
        let hits = Some(
            members
                .iter()
                .map(|m| GroupMemberSearchResult {
                    user_id: m.user_id,
                    display_name: m.username.clone(),
                    avatar_url: None,
                    on_ultros: true,
                })
                .collect::<Vec<_>>(),
        );
        let query = &Query::parse(&"/groups/7?find=Player&lang=fr".parse().unwrap());
        let cx = &Cx::new();
        view! {
            roster(locale:Locale::fr,query:query,viewer:viewer,group:&group,roles:roles,members:&members,selected:selected,hits:hits)
        }.single().await.unwrap().render(cx)
    }

    #[tokio::test]
    async fn owner_can_re_add_only_the_synced_member_without_changing_their_roles() {
        let html = render_roster(1, None, false).await;
        let (roster, picker) = html.split_once(r#"id="tc-add-member""#).unwrap();
        assert!(roster.replace("&amp;", "&").contains("?role=6&lang=fr"));
        assert!(!roster.contains(r#"name="person" value="2""#));
        assert_eq!(picker.matches(r#"value="add""#).count(), 1);
        assert!(picker.contains(r#"name="person" value="2""#));
        assert!(picker.contains(td_string!(Locale::fr, lists_workspace_add)));
        assert!(!picker.contains(r#"name="role""#));
        assert!(
            !render_roster(2, None, false)
                .await
                .contains("tc-add-member")
        );
        assert!(
            !render_roster(1, None, true)
                .await
                .contains(r#"value="add""#)
        );
    }

    #[tokio::test]
    async fn role_picker_excludes_role_members_and_discord_membership_is_read_only() {
        let html = render_roster(1, Some(5), false).await;
        let (_, picker) = html.split_once(r#"id="tc-add-member""#).unwrap();
        assert!(picker.contains(r#"name="role" value="5""#));
        assert!(picker.contains(r#"name="person" value="3""#));
        assert!(!picker.contains(r#"name="person" value="2""#));
        let synced = render_roster(1, Some(6), false).await;
        assert!(!synced.contains("tc-add-member"));
        assert!(!synced.contains(r#"value="detach""#));
    }
}
