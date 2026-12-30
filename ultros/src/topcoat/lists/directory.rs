//! List management is deliberately separate from editing quantities.
//! Checking one directory never loads a shopping cart or a document snapshot.
//! Progress for the lists on screen comes from one grouped count.
use super::*;
use crate::web::{self, oauth::AuthDiscordUser};
use axum::{
    Form,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use ultros_api_types::list::List;
use ultros_app::i18n::{Locale, td_string};
use ultros_db::lists::ListProgress;

const PAGE: usize = 50;

struct Entry {
    grant: ListWithPermission,
    market: String,
    direct: bool,
}
impl Entry {
    fn matches(&self, needle: &str) -> bool {
        needle.is_empty()
            || [&self.grant.list.name, &self.market]
                .into_iter()
                .chain(self.grant.owner_name.iter())
                .any(|s| s.to_lowercase().contains(needle))
    }
    fn owner(&self, viewer: i64) -> bool {
        self.grant.list.owner == viewer
    }
}

/// What opening the list would tell you first.
fn left_in(locale: Locale, progress: &ListProgress) -> String {
    if locale == Locale::en {
        let items = format!(
            "{} {}",
            i18n::gil_in(locale, progress.items),
            if progress.items == 1 { "item" } else { "items" }
        );
        return match progress.wanted - progress.acquired {
            0 => format!("{items} · all acquired"),
            left => format!("{items} · {} left to buy", i18n::gil_in(locale, left)),
        };
    }
    let items_text = format!(
        "{} {}",
        i18n::gil_in(locale, progress.items),
        td_string!(locale, items)
    );
    match progress.wanted - progress.acquired {
        0 => format!("{items_text} · {}", td_string!(locale, list_view_done)),
        left => format!(
            "{items_text} · {}",
            td_string!(
                locale,
                list_view_count_remaining,
                count = i18n::gil_in(locale, left)
            )
        ),
    }
}

fn revision(name: &str, version: Option<&[u8]>) -> String {
    let version = version.map(project::stamp).unwrap_or_default();
    project::stamp(format!("{version}:{name}").as_bytes())
}

fn status_in(locale: Locale, value: &str) -> &'static str {
    if locale == Locale::en {
        return match value {
            "created" => "List created. Open it to add items or recipes.",
            "deleted" => "List deleted.",
            "left" => "Direct access removed. Group and role access still apply.",
            "changed" => {
                "The list or account changed. Review the current list before trying again."
            }
            "failed" => "Couldn’t confirm this change. Review your lists before trying again.",
            _ => "",
        };
    }
    match value {
        "created" => td_string!(locale, online_connected),
        "deleted" => td_string!(locale, list_view_delete_list),
        "left" => td_string!(locale, leave_list),
        "changed" => td_string!(locale, list_account_changed_help),
        "failed" => td_string!(locale, list_shop_update_failed),
        _ => "",
    }
}

pub(in crate::topcoat) async fn index(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let db = &site.state.db;
    let q = &site.query;
    let viewer = user.map(|u| u.id as i64).unwrap_or_default();
    let writable = !ultros_server_core::lists_readonly::lists_readonly();
    let mut entries = Vec::new();
    if user.is_some() {
        for row in db.list_directory(viewer).await.ok()?.into_iter().rev() {
            let permission = row.permission();
            let list = List::try_from(row.list).ok()?;
            let market = site
                .state
                .world_helper
                .lookup_selector(list.wdr_filter)
                .map(|w| w.get_name().to_owned())
                .unwrap_or_else(|| "—".into());
            entries.push(Entry {
                grant: ListWithPermission {
                    list,
                    permission,
                    owner_name: row.owner_name,
                },
                market,
                direct: row.direct,
            });
        }
    }
    let find = q.get("find").trim();
    if find.len() > 480 {
        return None;
    }
    let needle = find.to_lowercase();
    let rows = entries
        .iter()
        .filter(|entry| entry.matches(&needle))
        .collect::<Vec<_>>();
    let page = q.page(rows.len(), PAGE);
    let manage = q.get("manage").parse::<i32>().ok();
    let review = entries.iter().find(|entry| {
        writable && Some(entry.grant.list.id) == manage && (entry.owner(viewer) || entry.direct)
    });
    let stamp = if let Some(entry) = review.filter(|entry| entry.owner(viewer)) {
        let list = &entry.grant.list;
        let versions = db
            .authorized_list_versions(vec![list.id], viewer)
            .await
            .ok()?;
        revision(&list.name, versions.get(&list.id).map(Vec::as_slice))
    } else {
        String::new()
    };
    let review = review.map(|entry| (entry, &entry.grant.list, entry.owner(viewer)));
    let shown = rows
        .iter()
        .copied()
        .skip((page - 1) * PAGE)
        .take(PAGE)
        .collect::<Vec<_>>();
    let ids = shown
        .iter()
        .map(|entry| entry.grant.list.id)
        .collect::<Vec<_>>();
    // The cards still work without it, so a failed count is not a failed page.
    let progress = db.list_progress(&ids).await.unwrap_or_default();
    let visible = shown.into_iter().map(|entry| {
        (
            entry,
            &entry.grant.list,
            entry.grant.list.id,
            entry.owner(viewer),
            progress.get(&entry.grant.list.id),
        )
    });
    let locale = site.locale;
    let notice = status_in(locale, q.get("status"));
    let count = rows.len();
    let total = entries.len();
    let heading = if locale == Locale::en {
        "Shopping lists"
    } else {
        td_string!(locale, lists_page_title)
    };
    let shortcuts_aria = if locale == Locale::en {
        "List shortcuts"
    } else {
        td_string!(locale, lists)
    };
    let device_lists_label = if locale == Locale::en {
        "Device lists"
    } else {
        td_string!(locale, guest_workspace_directory_label)
    };
    let new_account_list = if locale == Locale::en {
        "New account list"
    } else {
        td_string!(locale, online_new)
    };
    let cancel_label = if locale == Locale::en {
        "Cancel"
    } else {
        td_string!(locale, cancel)
    };
    let delete_list_label = if locale == Locale::en {
        "Delete list"
    } else {
        td_string!(locale, list_view_delete_list)
    };
    let leave_list_label = if locale == Locale::en {
        "Leave list"
    } else {
        td_string!(locale, leave_list)
    };
    let confirm_delete_label = if locale == Locale::en {
        "Type DELETE to confirm".to_owned()
    } else {
        format!("{} (DELETE)", td_string!(locale, lists_shop_confirm_route))
    };
    let cant_manage = if locale == Locale::en {
        "This list can’t be managed from this account."
    } else {
        td_string!(locale, list_account_changed_help)
    };
    let accounts_heading = if locale == Locale::en {
        if total == 1 {
            "1 list".to_owned()
        } else if total > 0 {
            format!("{total} lists")
        } else {
            "Your lists".to_owned()
        }
    } else if total > 0 {
        format!("{} ({})", td_string!(locale, lists), site.gil(total as u64))
    } else {
        td_string!(locale, lists).to_owned()
    };
    let filter_lists = if locale == Locale::en {
        "Filter lists"
    } else {
        td_string!(locale, analyzer_add_filter)
    };
    let filter_placeholder = if locale == Locale::en {
        "List, market or owner"
    } else {
        td_string!(locale, search)
    };
    let find_btn = if locale == Locale::en {
        "Find"
    } else {
        td_string!(locale, search)
    };
    let clear_btn = if locale == Locale::en {
        "Clear"
    } else {
        td_string!(locale, list_view_clear_world_exclusions)
    };
    let redeem_summary = if locale == Locale::en {
        "Redeem invite"
    } else {
        td_string!(locale, lists_redeem_invite_label)
    };
    let invite_code_label = if locale == Locale::en {
        "List invite code"
    } else {
        td_string!(locale, lists_invite_code_placeholder)
    };
    let accept_invite_btn = if locale == Locale::en {
        "Accept invitation"
    } else {
        td_string!(locale, lists_accept_invite_heading)
    };
    let no_account_lists = if locale == Locale::en {
        "No account lists yet. Make one below, or keep a private list on this device."
    } else {
        td_string!(locale, online_empty)
    };
    let no_matches_msg = if locale == Locale::en {
        "No lists match this search. "
    } else {
        td_string!(locale, search_no_results)
    };
    let show_all_lists = if locale == Locale::en {
        "Show all lists"
    } else {
        td_string!(locale, lists_back_to_lists_link)
    };
    let acquired_label = if locale == Locale::en {
        "Acquired"
    } else {
        td_string!(locale, list_view_acquired)
    };
    let share_label = if locale == Locale::en {
        "Share"
    } else {
        td_string!(locale, lists_share_list)
    };
    let name_market_label = if locale == Locale::en {
        "Name & market"
    } else {
        td_string!(locale, list_view_settings)
    };
    let activity_label = if locale == Locale::en {
        "Activity"
    } else {
        td_string!(locale, list_view_activity_heading)
    };
    let delete_ellipsis = if locale == Locale::en {
        "Delete…"
    } else {
        td_string!(locale, delete)
    };
    let leave_ellipsis = if locale == Locale::en {
        "Leave…"
    } else {
        td_string!(locale, leave_list)
    };
    let list_name_placeholder = if locale == Locale::en {
        "List name"
    } else {
        td_string!(locale, guest_workspace_name)
    };
    let market_label = if locale == Locale::en {
        "Market"
    } else {
        td_string!(locale, list_recovery_scope)
    };
    let choose_market = if locale == Locale::en {
        "Choose market"
    } else {
        td_string!(locale, a11y_choose_world)
    };
    let all_worlds_suffix = if locale == Locale::en {
        "All worlds"
    } else {
        td_string!(locale, region)
    };
    let dc_suffix = if locale == Locale::en {
        "DC"
    } else {
        td_string!(locale, datacenter)
    };
    let create_list_btn = if locale == Locale::en {
        "Create list"
    } else {
        td_string!(locale, create_list)
    };
    let saved_on_device = if locale == Locale::en {
        "Saved on this device"
    } else {
        td_string!(locale, guest_workspace_saved)
    };
    let import_backup_label = if locale == Locale::en {
        "Import a backup"
    } else {
        td_string!(locale, online_restore)
    };
    let open_device_lists = if locale == Locale::en {
        "Open device lists"
    } else {
        td_string!(locale, guest_workspace_directory_label)
    };
    let new_device_list = if locale == Locale::en {
        "New device list"
    } else {
        td_string!(locale, guest_workspace_new_name)
    };
    let create_on_device = if locale == Locale::en {
        "Create on device"
    } else {
        td_string!(locale, guest_workspace_create)
    };
    let restore_backup = if locale == Locale::en {
        "Restore a backup"
    } else {
        td_string!(locale, online_restore)
    };
    let device_warning = if locale == Locale::en {
        "Only this browser has a copy. Download a backup before clearing site data."
    } else {
        td_string!(locale, guest_workspace_backup_warning)
    };
    let page_desc = if locale == Locale::en {
        "Manage device, account and shared shopping lists."
    } else {
        td_string!(locale, lists_tool_summary)
    };
    let content = markup! {
        <section id="tc-directory">
            <div class="tc-title">
                <h1>(heading)</h1>
                if user.is_some(){
                    <nav class="tc-controls" aria-label=(shortcuts_aria)>
                        <a href="#tc-local-lists">(device_lists_label)</a>
                        if writable{<a href="#tc-create-list" id="tc-account-create" class="tc-view-button">(new_account_list)</a>}
                    </nav>
                }
            </div>
            if !notice.is_empty(){<p class="tc-note" role="status">(notice)</p>}
            if let Some((entry,list,owner))=review {
                <section id="tc-list-review" aria-labelledby="tc-review-heading">
                    <h2 id="tc-review-heading">(if owner {
                        if locale == Locale::en {
                            format!("Delete “{}”?", list.name)
                        } else {
                            format!("{}: {}", td_string!(locale, list_view_delete_list), list.name)
                        }
                    } else if locale == Locale::en {
                        format!("Leave “{}”?", list.name)
                    } else {
                        format!("{}: {}", td_string!(locale, leave_list), list.name)
                    })</h2>
                    <p class="tc-dim">(&entry.market)" · "(access_in(locale, &entry.grant))" · #"(list.id)</p>
                    if owner{
                        <p>(if locale == Locale::en {
                            "This permanently removes the list, shopping progress and recipes for everyone with access. It can’t be undone.".to_owned()
                        } else {
                            td_string!(locale, list_delete_confirm_body, name = list.name.as_str())
                        })</p>
                    }else{
                        <p>(if locale == Locale::en {
                            "Remove your direct access to this list. Other members keep their access. You may still see the list through a group or role."
                        } else {
                            td_string!(locale, leave_list_confirm)
                        })</p>
                    }
                    <form id="tc-manage-list" method="post" action=(format!("/market-beta/list/{}/manage",list.id)) class="tc-controls">
                        (q.lang_field())
                        <input type="hidden" name="viewer" value=(viewer)>
                        <input type="hidden" name="list" value=(list.id)>
                        <input type="hidden" name="action" value=(if owner{"delete"}else{"leave"})>
                        if owner{
                            <input type="hidden" name="revision" value=(&stamp)>
                            <label>(&confirm_delete_label)<input name="confirm" required="required" pattern="DELETE" autocomplete="off" maxlength="6"></label>
                        }
                        <a href=(q.url(&[("manage",""),("status","")]))>(cancel_label)</a>
                        <button type="submit">(if owner{delete_list_label}else{leave_list_label})</button>
                        <output></output>
                    </form>
                    <noscript><p>"Before confirming, sync any offline changes in the "<a href=(q.nav(format!("/list/{}?full=1",list.id)))>"full editor"</a>"."</p></noscript>
                </section>
            }else if manage.is_some(){
                <p class="tc-note" role="status">(cant_manage)</p>
            }
            if user.is_some(){
                <div class="tc-title" id="tc-accounts">
                    <h2>(&accounts_heading)</h2>
                    if total>8 || !needle.is_empty(){
                        <form class="tc-controls" method="get" action="/list#tc-accounts" role="search" aria-label=(heading)>
                            (q.lang_field())
                            <label>(filter_lists)<input name="find" type="search" value=(find) placeholder=(filter_placeholder) maxlength="120"></label>
                            <button>(find_btn)</button>
                            if !needle.is_empty(){<a href=(q.nav("/list#tc-accounts"))>(clear_btn)</a>}
                        </form>
                    }
                    if writable {
                        <details id="tc-list-join">
                            <summary>(redeem_summary)</summary>
                            <form method="post" action=(community::ACTION) class="tc-controls">
                                (q.lang_field())
                                <input type="hidden" name="viewer" value=(viewer)>
                                <label>(invite_code_label)
                                    <input name="token" required="required" maxlength="128" autocomplete="off"
                                        autocapitalize="none" spellcheck="false" pattern="(?:[A-Za-z0-9_]|-){1,128}"
                                        title="Enter the code at the end of the list invitation link.">
                                </label>
                                <button name="action" value="accept-list">(accept_invite_btn)</button>
                            </form>
                            <p class="tc-dim">"Use the code after /list/invite/ in the link your friend sent."</p>
                        </details>
                    }
                </div>
                if total==0{
                    <p class="tc-note">(no_account_lists)</p>
                }else if count==0{
                    <p class="tc-note">(no_matches_msg)(if locale != Locale::en { " " } else { "" })<a href=(q.nav("/list#tc-accounts"))>(show_all_lists)</a></p>
                }else{
                    <ul class="tc-directory-rows tc-cards" aria-label=(heading)>
                        for (entry,list,id,owner,done) in visible {
                            <li data-account-list=(id)>
                                <div class="tc-directory-main">
                                    <a href=(q.nav(format!("/list/{id}"))) aria-describedby=(format!("tc-list-meta-{id}"))>(&list.name)</a>
                                    <small id=(format!("tc-list-meta-{id}"))>(&entry.market)" · "(access_in(locale, &entry.grant))
                                        if !owner{
                                            if let Some(name)=&entry.grant.owner_name {
                                                " · "(if locale == Locale::en {
                                                    format!("Shared by {name}")
                                                } else {
                                                    td_string!(locale, list_shared_by, name = name.as_str())
                                                })
                                            }
                                            if !entry.direct {" · "(if locale == Locale::en { "Group access" } else { td_string!(locale, online_invite_group) })}
                                        }
                                    </small>
                                    if let Some(done)=done {
                                        <small class="tc-list-progress"><span>(left_in(locale, done))</span>
                                            <progress aria-label=(acquired_label) value=(done.acquired) max=(done.wanted)></progress>
                                        </small>
                                    }
                                </div>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(format!("{} · {} · #{}", td_string!(locale, online_more), list.name, id))></summary>
                                    <div>
                                        if writable && owner {
                                            <a href=(q.nav(format!("/list/{id}?share=1")))>(share_label)</a>
                                            <a href=(q.nav(format!("/list/{id}?mode=build#tc-list-settings")))>(name_market_label)</a>
                                        }
                                        <a href=(q.nav(format!("/list/{id}?mode=activity")))>(activity_label)</a>
                                        if writable && (owner || entry.direct) {
                                            <a class="tc-review-link" href=(format!("{}#tc-list-review",q.url(&[("manage",&id.to_string()),("status","")])) )>
                                                (if owner{delete_ellipsis}else{leave_ellipsis})
                                            </a>
                                        }
                                    </div>
                                </details>
                            </li>
                        }
                    </ul>
                    if count>PAGE{
                        <nav class="tc-pager" aria-label=(heading)>
                            if page>1 {<a href=(format!("{}#tc-accounts",q.url(&[("page",&(page-1).to_string()),("manage",""),("status","")])))>(if locale == Locale::en { "← Previous" } else { "←" })</a>}
                            <span>(if locale == Locale::en {
                                format!("Page {page} of {}", count.div_ceil(PAGE))
                            } else {
                                format!("{} / {}", site.gil(page as u64), site.gil(count.div_ceil(PAGE) as u64))
                            })</span>
                            if page*PAGE<count{<a href=(format!("{}#tc-accounts",q.url(&[("page",&(page+1).to_string()),("manage",""),("status","")])))>(if locale == Locale::en { "Next →" } else { "→" })</a>}
                        </nav>
                    }
                }
                if user.is_some() && writable {
                    <form id="tc-create-list" class="tc-controls tc-write" hidden="hidden">
                        <label>(new_account_list)<input name="title" required="required" maxlength="100" placeholder=(list_name_placeholder)></label>
                        <label>(market_label)<select name="scope" data-place="true" required="required">
                            if let Some(w)=site.home.and_then(|n|site.state.world_helper.lookup_world_by_name(n)).and_then(|r|r.as_world()) {
                                <option value=(format!("World-{}",w.id))>(&w.name)</option>
                            }else{<option value="">(choose_market)</option>}
                            for region in &site.state.world_helper.world_data().regions {
                                <optgroup label=(&region.name)><option value=(format!("Region-{}",region.id))>(&region.name)" · "(all_worlds_suffix)</option>
                                for dc in &region.datacenters {
                                    <option value=(format!("Datacenter-{}",dc.id))>(&dc.name)" · "(dc_suffix)</option>
                                    for w in &dc.worlds {<option value=(format!("World-{}",w.id))>(&w.name)</option>}
                                }
                                </optgroup>
                            }
                        </select></label>
                        <button>(create_list_btn)</button><output></output>
                    </form>
                }
            }
            <div class="tc-title" id="tc-local-lists"><h2>(saved_on_device)</h2>if device::bundle().is_none(){<a href=(q.nav("/list?full=1"))>(import_backup_label)</a>}</div>
            <div class="tc-links" id="tc-devices"><a href=(q.nav("/list?full=1"))>(open_device_lists)</a></div>
            if device::bundle().is_some(){
                <div id="tc-device-actions" hidden="hidden">
                    <form id="tc-create-device" class="tc-controls">
                        <label>(new_device_list)<input name="title" autocomplete="off" required="required" maxlength="100" placeholder=(list_name_placeholder)></label>
                        <button type="submit">(create_on_device)</button>
                        <label class="tc-import-file">(restore_backup)<input type="file" accept="application/json,.json" name="backup"></label>
                    </form>
                    <p class="tc-dim" role="status">(device_warning)</p>
                </div>
            }
            if user.is_none(){
                (blank(
                    "AiOrderedListOutlined",
                    if locale == Locale::en {
                        "Shop from any device"
                    } else {
                        td_string!(locale, lists_empty_title)
                    },
                    if locale == Locale::en {
                        "Sign in to open your saved lists anywhere and share them with friends."
                    } else {
                        td_string!(locale, lists_empty_body)
                    },
                    &q.login_to("/list"),
                    if locale == Locale::en {
                        "Sign in with Discord"
                    } else {
                        td_string!(locale, sign_in_discord)
                    },
                ))
            }
        </section>
    };
    Some(site.page(heading.into(), page_desc.into(), content))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FormData {
    lang: Option<String>,
    viewer: u64,
    list: i32,
    action: String,
    revision: Option<String>,
    confirm: Option<String>,
}

pub(crate) async fn change(
    State(state): State<WebState>,
    Path(id): Path<i32>,
    user: AuthDiscordUser,
    headers: HeaderMap,
    Form(input): Form<FormData>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none()
        || ultros_server_core::lists_readonly::lists_readonly()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if id <= 0 || input.list != id {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let viewer = user.id as i64;
    let result = match input.action.as_str() {
        _ if user.id != input.viewer => "changed",
        "delete" if input.confirm.as_deref() == Some("DELETE") => {
            let Some(stamp) = input.revision else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            match web::remove_owned_list(
                &state.db,
                &state.event_senders,
                id,
                viewer,
                |list, version| stamp == revision(&list.name, version),
            )
            .await
            {
                Ok(true) => "deleted",
                Ok(false) => "changed",
                Err(_) => "failed",
            }
        }
        "leave" => match state.db.list_directory(viewer).await {
            Ok(entries)
                if entries
                    .iter()
                    .any(|row| row.list.id == id && row.list.owner != viewer && row.direct) =>
            {
                if web::unshare_list_from_user(
                    State(state.db),
                    State(state.event_senders),
                    user,
                    Path((id, viewer)),
                )
                .await
                .is_ok()
                {
                    "left"
                } else {
                    "failed"
                }
            }
            Ok(_) => "changed",
            Err(_) => "failed",
        },
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    shell::form_redirect(&format!("/list?status={result}"), input.lang.as_deref()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deletion_review_matches_the_visible_name_and_revision() {
        let fresh = revision("My list", None);
        assert_ne!(fresh, revision("My list", Some(&[])));
        assert_ne!(fresh, revision("New name", None));
        assert_ne!(
            revision("My list", Some(&[1])),
            revision("My list", Some(&[2]))
        );
    }
}
