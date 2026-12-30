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
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = if is_en {
        "Share list"
    } else {
        td_string!(locale, lists_share_list)
    };
    let description = if is_en {
        "Choose who can view or edit this list."
    } else {
        td_string!(locale, lists_share_access_tip)
    };
    let Some(user) = user else {
        return sign_in(
            site,
            if is_en { "List sharing" } else { title },
            description,
        )
        .await;
    };
    let viewer = user.id;
    let db = &site.state.db;
    let Ok((list, _)) = db.get_list(id, viewer as i64).await else {
        return None;
    };
    if list.owner != viewer as i64 || ultros_server_core::lists_readonly::lists_readonly() {
        let back_list = if is_en {
            "Back to list"
        } else {
            td_string!(locale, lists_back_to_lists_link)
        };
        let content = markup! {
            <section class="tc-access"><h1>(if is_en { "List sharing unavailable" } else { title })</h1>
                <p class="tc-note">"Only the list owner can change sharing, and list changes must be enabled."</p>
                <a href=(site.query.nav(format!("/list/{id}")))>(back_list)</a>
            </section>
        };
        return Some(site.page(
            if is_en { "List sharing" } else { title }.into(),
            description.into(),
            content,
        ));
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
    let person_kind = if is_en {
        "Person"
    } else {
        td_string!(locale, online_invite_user)
    };
    let group_kind = td_string!(locale, online_invite_group);
    let role_kind = if is_en {
        "Role"
    } else {
        td_string!(locale, groups_roles_heading)
    };
    let mut grants = people
        .into_iter()
        .map(|p| Grant {
            title: p.username,
            kind: person_kind,
            key: "person",
            value: p.user_id,
            permission: p.permission,
        })
        .chain(teams.into_iter().map(|g| Grant {
            title: g.group_name,
            kind: group_kind,
            key: "group",
            value: g.group_id.into(),
            permission: g.permission,
        }))
        .chain(subsets.into_iter().map(|r| Grant {
            title: format!("{} · {}", r.group_name, r.role_name),
            kind: role_kind,
            key: "role",
            value: r.role_id.into(),
            permission: r.permission,
        }))
        .collect::<Vec<_>>();
    grants.sort_by_cached_key(|g| (g.kind, g.title.to_lowercase(), g.value));
    let status = message_in(locale, q);
    let manage_groups = if is_en {
        "Manage groups"
    } else {
        td_string!(locale, groups)
    };
    let invite_links_label = if is_en {
        "Invite links"
    } else {
        td_string!(locale, groups_invite_links_heading)
    };
    let who_access = td_string!(locale, lists_who_has_access_heading);
    let read_label = td_string!(locale, permission_read);
    let write_label = td_string!(locale, permission_write);
    let save_label = td_string!(locale, save);
    let stop_sharing = if is_en {
        "Stop sharing"
    } else {
        td_string!(locale, lists_workspace_remove)
    };
    let share_person_heading = if is_en {
        "Share with a person"
    } else {
        td_string!(locale, lists_share_manual_user_heading)
    };
    let discord_id_label = if is_en {
        "Discord user ID"
    } else {
        td_string!(locale, lists_share_manual_user_placeholder)
    };
    let share_user_btn = if is_en {
        "Share with person"
    } else {
        td_string!(locale, lists_share_manual_user_button)
    };
    let share_group_heading = if is_en {
        "Share with a group or role"
    } else {
        td_string!(locale, lists_share_group_heading)
    };
    let choose_group = if is_en {
        "Choose group"
    } else {
        td_string!(locale, lists_share_group_placeholder)
    };
    let share_everyone_btn = if is_en {
        "Share with everyone in this group"
    } else {
        td_string!(locale, lists_share_group_button)
    };
    let only_one_role = if is_en {
        "Only one role"
    } else {
        td_string!(locale, lists_share_role_label)
    };
    let share_role_btn = if is_en {
        "Share with role"
    } else {
        td_string!(locale, lists_share_group_button)
    };
    use ::topcoat::view::ViewExt;
    let cx = &Cx::new();
    let content = view! {
        <section id="tc-sharing" class="tc-access">
            <div class="tc-title">
                <div><a href=(site.query.nav(format!("/list/{id}")))>"← "(&list.name)</a><h1>(title)</h1></div>
                <nav class="tc-controls" aria-label="Sharing tools"><a href=(site.query.nav("/groups"))>(manage_groups)</a><a href="#tc-invitations">(invite_links_label)</a></nav>
            </div>
            if !status.is_empty(){<p class="tc-notice" role="status">(status)</p>}
            <section id="tc-grants" class="tc-preference">
                <h2>(who_access)" · "(grants.len())</h2>
                if grants.is_empty(){<p>"No direct shares yet. Add a person or a group, choose a role or send an invite link."</p>}
                else{
                    if is_en {<p>"Removing a share keeps any other access granted through a group or role."</p>}
                    <ul class="tc-roster">
                        for grant in &grants{
                            <li>
                                <div class="tc-person">
                                    <span class="tc-initial" aria-hidden="true">(initial(&grant.title))</span>
                                    <div><strong>(&grant.title)</strong><small>(grant.kind)</small></div>
                                </div>
                                <form class="tc-controls" method="post" action=(ACTION) data-quiet="true">
                                    identity(q:q,viewer:viewer,id:id)
                                    <input type="hidden" name=(grant.key) value=(grant.value)>
                                    <label><select name="permission" aria-label=(format!("Access for {}",grant.title))>
                                        <option value="read" selected=(grant.permission==ListPermission::Read)>(read_label)</option>
                                        <option value="write" selected=(grant.permission==ListPermission::Write)>(write_label)</option>
                                    </select></label>
                                    <button name="action" value=(format!("share-{}",if grant.key=="person"{"user"}else{grant.key}))>(save_label)</button>
                                    <details class="tc-menu" name="row-menu">
                                        <summary aria-label=(format!("More for {}",grant.title))></summary>
                                        <div><button class="tc-revoke" name="action" value=(format!("unshare-{}",if grant.key=="person"{"user"}else{grant.key}))>(stop_sharing)</button></div>
                                    </details>
                                </form>
                            </li>
                        }
                    </ul>
                }
            </section>
            <section class="tc-preference">
                <h2>(share_person_heading)</h2>
                <form method="post" action=(ACTION) class="tc-controls">
                    identity(q:q,viewer:viewer,id:id)
                    <label>(discord_id_label)<input name="person" inputmode="numeric" pattern=(r"\s*[0-9]{1,19}\s*") required="required"></label>
                    access_options(locale: locale)
                    <button name="action" value="share-user">(share_user_btn)</button>
                </form>
            </section>
            <section class="tc-preference" id="tc-team">
                <div class="tc-title"><h2>(share_group_heading)</h2><a href=(site.query.nav("/groups"))>(manage_groups)</a></div>
                if groups.is_empty(){
                    if is_en {
                        <p><a href=(site.query.nav("/groups"))>"Create or join a group"</a>" to share this list with several people at once."</p>
                    } else {
                        <p>(td_string!(locale, lists_share_no_groups_help))" "<a href=(site.query.nav("/groups"))>(manage_groups)</a></p>
                    }
                }
                else{
                    // Without the change handler, pick a different group on a
                    // page where the previous group's grants cannot be submitted.
                    <form method="get" action=(format!("/list/{id}#tc-team")) hidden=(linked.is_some())>
                        (q.lang_field())
                        <input type="hidden" name="share" value="1">
                        <div class="tc-controls">
                            <label>(group_kind)<select name="group" required="required">
                                <option value="">(choose_group)</option>
                                for group in groups{
                                    <option value=(group.id) selected=(Some(group.id)==selected)>(&group.name)</option>
                                }
                            </select></label>
                            <button>(if is_en { "Show options" } else { td_string!(locale, options) })</button>
                        </div>
                    </form>
                    if let Some(group)=linked{
                        <a id="tc-change-group" href=(format!("{}#tc-team",q.url(&[("group",""),("status","")])))>(choose_group)</a>
                        <h3>(&group.name)</h3>
                        <form class="tc-controls" method="post" action=(ACTION)>
                            identity(q:q,viewer:viewer,id:id)
                            <input type="hidden" name="group" value=(group.id)>
                            access_options(locale: locale)
                            <button name="action" value="share-group">(share_everyone_btn)</button>
                        </form>
                        if let Some(roles)=roles{
                            if roles.is_empty(){<p>(td_string!(locale, groups_role_none))" "<a href=(site.query.nav(format!("/groups/{}?tab=roles",group.id)))>(td_string!(locale, groups_roles_heading))</a></p>}
                            else{
                                <form class="tc-controls" method="post" action=(ACTION)>
                                    identity(q:q,viewer:viewer,id:id)
                                    <label>(only_one_role)<select name="role" required="required">
                                        <option value="">(if is_en { "Choose role" } else { only_one_role })</option>
                                        for role in roles{
                                            <option value=(role.id)>(&role.name)" · "(member_count_label(locale, role.member_count))</option>
                                        }
                                    </select></label>
                                    access_options(locale: locale)
                                    <button name="action" value="share-role">(share_role_btn)</button>
                                </form>
                            }
                        }else{<p role="status">"Roles unavailable. Refresh to try again."</p>}
                    }
                }
            </section>
            invite_controls(q:q,locale:locale,viewer:viewer,id:id,list:true,links:invites)
        </section>
    }.single().await.ok()?.render(cx);
    Some(site.page(title.into(), description.into(), content))
}
