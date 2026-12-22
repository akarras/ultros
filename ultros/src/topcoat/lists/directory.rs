//! List management is deliberately separate from editing quantities.
//! Checking one directory never loads a shopping cart or a document snapshot.
//! Progress for the lists on screen comes from one grouped count.
use super::*;
use crate::web::{self, oauth::AuthDiscordUser};
use axum::{
    Form,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use ultros_api_types::list::List;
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
fn left(progress: &ListProgress) -> String {
    let items = format!(
        "{} {}",
        gil(progress.items),
        if progress.items == 1 { "item" } else { "items" }
    );
    match progress.wanted - progress.acquired {
        0 => format!("{items} · all acquired"),
        left => format!("{items} · {} left to buy", gil(left)),
    }
}

fn revision(name: &str, version: Option<&[u8]>) -> String {
    let version = version.map(project::stamp).unwrap_or_default();
    project::stamp(format!("{version}:{name}").as_bytes())
}

fn status(value: &str) -> &'static str {
    match value {
        "created" => "List created. Open it to add items or recipes.",
        "deleted" => "List deleted.",
        "left" => "Direct access removed. Group and role access still apply.",
        "changed" => "The list or account changed. Review the current list before trying again.",
        "failed" => "Couldn’t confirm this change. Review your lists before trying again.",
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
    let notice = status(q.get("status"));
    let count = rows.len();
    let total = entries.len();
    let content = markup! {
        <section id="tc-directory">
            <div class="tc-title">
                <h1>"Shopping lists"</h1>
                if user.is_some(){
                    <nav class="tc-controls" aria-label="List shortcuts">
                        <a href="#tc-local-lists">"Device lists"</a>
                        if writable{<a href="#tc-create-list" id="tc-account-create" class="tc-view-button" hidden="hidden">"New account list"</a>}
                    </nav>
                }
            </div>
            if !notice.is_empty(){<p class="tc-note" role="status">(notice)</p>}
            if let Some((entry,list,owner))=review {
                <section id="tc-list-review" aria-labelledby="tc-review-heading">
                    <h2 id="tc-review-heading">(if owner{"Delete “"}else{"Leave “"})(&list.name)"”?"</h2>
                    <p class="tc-dim">(&entry.market)" · "(access(&entry.grant))" · List #"(list.id)</p>
                    if owner{
                        <p>"This permanently removes the list, shopping progress and recipes for everyone with access. It can’t be undone."</p>
                    }else{
                        <p>"Remove your direct access to this list. Other members keep their access. You may still see the list through a group or role."</p>
                    }
                    <form id="tc-manage-list" method="post" action=(format!("/market-beta/list/{}/manage",list.id)) class="tc-controls">
                        <input type="hidden" name="viewer" value=(viewer)>
                        <input type="hidden" name="list" value=(list.id)>
                        <input type="hidden" name="action" value=(if owner{"delete"}else{"leave"})>
                        if owner{
                            <input type="hidden" name="revision" value=(&stamp)>
                            <label>"Type DELETE to confirm"<input name="confirm" required="required" pattern="DELETE" autocomplete="off" maxlength="6"></label>
                        }
                        <a href=(q.url(&[("manage",""),("status","")]))>"Cancel"</a>
                        <button type="submit">(if owner{"Delete list"}else{"Leave list"})</button>
                        <output></output>
                    </form>
                    <noscript><p>"Before confirming, sync any offline changes in the "<a href=(format!("/list/{}?full=1",list.id))>"full editor"</a>"."</p></noscript>
                </section>
            }else if manage.is_some(){
                <p class="tc-note" role="status">"This list can’t be managed from this account."</p>
            }
            if user.is_some(){
                <div class="tc-title" id="tc-accounts">
                    <h2>(if total==1{"1 list".to_owned()}else if total>0{format!("{total} lists")}else{"Your lists".to_owned()})</h2>
                    if total>8 || !needle.is_empty(){
                        <form class="tc-controls" method="get" action="/list#tc-accounts" role="search" aria-label="Account lists">
                            <label>"Filter lists"<input name="find" type="search" value=(find) placeholder="List, market or owner" maxlength="120"></label>
                            <button>"Find"</button>
                            if !needle.is_empty(){<a href="/list#tc-accounts">"Clear"</a>}
                        </form>
                    }
                    if writable {
                        <details id="tc-list-join">
                            <summary>"Redeem invite"</summary>
                            <form method="post" action=(community::ACTION) class="tc-controls">
                                <input type="hidden" name="viewer" value=(viewer)>
                                <label>"List invite code"
                                    <input name="token" required="required" maxlength="128" autocomplete="off"
                                        autocapitalize="none" spellcheck="false" pattern="(?:[A-Za-z0-9_]|-){1,128}"
                                        title="Enter the code at the end of the list invitation link.">
                                </label>
                                <button name="action" value="accept-list">"Accept invitation"</button>
                            </form>
                            <p class="tc-dim">"Use the code after /list/invite/ in the link your friend sent."</p>
                        </details>
                    }
                </div>
                if total==0{
                    <p class="tc-note">"No account lists yet. Make one below, or keep a private list on this device."</p>
                }else if count==0{
                    <p class="tc-note">"No lists match this search. "<a href="/list#tc-accounts">"Show all lists"</a></p>
                }else{
                    <ul class="tc-directory-rows tc-cards" aria-label="Account and shared shopping lists">
                        for (entry,list,id,owner,done) in visible {
                            <li data-account-list=(id)>
                                <div class="tc-directory-main">
                                    <a href=(format!("/list/{id}")) aria-describedby=(format!("tc-list-meta-{id}"))>(&list.name)</a>
                                    <small id=(format!("tc-list-meta-{id}"))>(&entry.market)" · "(access(&entry.grant))
                                        if !owner{
                                            if let Some(name)=&entry.grant.owner_name {" · Shared by "(name)}
                                            if !entry.direct {" · Group access"}
                                        }
                                    </small>
                                    if let Some(done)=done {
                                        <small class="tc-list-progress"><span>(left(done))</span>
                                            <progress aria-label="Acquired" value=(done.acquired) max=(done.wanted)></progress>
                                        </small>
                                    }
                                </div>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(format!("More for {} · #{}",list.name,id))></summary>
                                    <div>
                                        if writable && owner {
                                            <a href=(format!("/list/{id}?share=1"))>"Share"</a>
                                            <a href=(format!("/list/{id}?mode=build#tc-list-settings"))>"Name & market"</a>
                                        }
                                        <a href=(format!("/list/{id}?mode=activity"))>"Activity"</a>
                                        if writable && (owner || entry.direct) {
                                            <a class="tc-review-link" href=(format!("{}#tc-list-review",q.url(&[("manage",&id.to_string()),("status","")])) )>
                                                (if owner{"Delete…"}else{"Leave…"})
                                            </a>
                                        }
                                    </div>
                                </details>
                            </li>
                        }
                    </ul>
                    if count>PAGE{
                        <nav class="tc-pager" aria-label="Account list pages">
                            if page>1 {<a href=(format!("{}#tc-accounts",q.url(&[("page",&(page-1).to_string()),("manage",""),("status","")])))>"← Previous"</a>}
                            <span>"Page "(page)" of "(count.div_ceil(PAGE))</span>
                            if page*PAGE<count{<a href=(format!("{}#tc-accounts",q.url(&[("page",&(page+1).to_string()),("manage",""),("status","")])))>"Next →"</a>}
                        </nav>
                    }
                }
                if user.is_some() && writable {
                    <form id="tc-create-list" class="tc-controls tc-write" hidden="hidden">
                        <label>"New account list"<input name="title" required="required" maxlength="100" placeholder="List name"></label>
                        <label>"Market"<select name="scope" data-place="true" required="required">
                            if let Some(w)=site.home.and_then(|n|site.state.world_helper.lookup_world_by_name(n)).and_then(|r|r.as_world()) {
                                <option value=(format!("World-{}",w.id))>(&w.name)</option>
                            }else{<option value="">"Choose market"</option>}
                            for region in &site.state.world_helper.world_data().regions {
                                <optgroup label=(&region.name)><option value=(format!("Region-{}",region.id))>(&region.name)" · All worlds"</option>
                                for dc in &region.datacenters {
                                    <option value=(format!("Datacenter-{}",dc.id))>(&dc.name)" · DC"</option>
                                    for w in &dc.worlds {<option value=(format!("World-{}",w.id))>(&w.name)</option>}
                                }
                                </optgroup>
                            }
                        </select></label>
                        <button>"Create list"</button><output></output>
                    </form>
                }
            }
            <div class="tc-title" id="tc-local-lists"><h2>"Saved on this device"</h2>if device::bundle().is_none(){<a href="/list?full=1">"Import a backup"</a>}</div>
            <div class="tc-links" id="tc-devices"><a href="/list?full=1">"Open device lists"</a></div>
            if device::bundle().is_some(){
                <div id="tc-device-actions" hidden="hidden">
                    <form id="tc-create-device" class="tc-controls">
                        <label>"New device list"<input name="title" autocomplete="off" required="required" maxlength="100" placeholder="List name"></label>
                        <button type="submit">"Create on device"</button>
                        <label class="tc-import-file">"Restore a backup"<input type="file" accept="application/json,.json" name="backup"></label>
                    </form>
                    <p class="tc-dim" role="status">"Only this browser has a copy. Download a backup before clearing site data."</p>
                </div>
            }
            if user.is_none(){
                (blank(
                    "AiOrderedListOutlined",
                    "Shop from any device",
                    "Sign in to open your saved lists anywhere and share them with friends.",
                    "/login?next=/list",
                    "Sign in with Discord",
                ))
            }
        </section>
    };
    Some(site.page(
        "Shopping lists".into(),
        "Manage device, account and shared shopping lists.".into(),
        content,
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FormData {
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
    Redirect::to(&format!("/list?status={result}")).into_response()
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
