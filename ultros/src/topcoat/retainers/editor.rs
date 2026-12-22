//! Manual links and in-game observations share the same grouping as the
//! listings dashboard. Character assignments always refer to Lodestone IDs.
use super::*;
use crate::web::{self, oauth::AuthDiscordUser};
use ::topcoat::{
    context::Cx,
    view::{ViewExt, view},
};
use axum::{
    Form,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};

const ACTION: &str = "/market-beta/retainers";

pub(in crate::topcoat) async fn render(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let title = "Manage retainers";
    let description = "Track your retainers, set their order and group them by character.";
    let Some(user) = user else {
        return Some(site.page(
            title.into(),
            description.into(),
            markup! {
                <div class="tc-title"><h1>(title)</h1></div>
                (blank(
                    "FaUserTieSolid",
                    "Find your retainers",
                    "Search by name, set their order and group them by character.",
                    "/login?next=/retainers/edit",
                    "Sign in with Discord",
                ))
            },
        ));
    };
    let owner = user.id as i64;
    let q = &site.query;
    let name = q.get("q").trim();
    if name.chars().count() > 40 {
        return None;
    }
    let world = match q.get("world") {
        "" => None,
        raw => Some(
            site.state
                .world_helper
                .lookup_world_by_name(raw)?
                .as_world()?,
        ),
    };
    let db = &site.state.db;
    let (retainers, linked, matches) = tokio::join!(
        db.website_retainers(owner),
        db.get_all_characters_for_discord_user(owner),
        db.search_retainer_prefix(name, world.map(|w| w.id)),
    );
    let characters = linked
        .ok()?
        .into_iter()
        .filter_map(|(_, c)| c)
        .collect::<Vec<_>>();
    let groups = retainers.ok()?.retainers;
    let tracking = groups
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|(_, r)| r.id))
        .collect::<std::collections::HashSet<_>>();
    let matches = matches.ok()?;
    let status = match q.get("status") {
        "tracked" => "Retainer added.",
        "removed" => "Retainer removed from your tracked listings.",
        "assigned" => "Character assignment updated.",
        "reordered" => "Retainer order saved.",
        "changed" => "The signed-in account changed. Check the account name and try again.",
        "stale" => "Your retainers changed in another tab. Check the current order and try again.",
        "error" => "Couldn’t save this change. Review the current assignments and try again.",
        _ => "",
    };
    let cx = &Cx::new();
    let content = view! {
        <div class="tc-title">
            <h1>(title)</h1>
            <nav class="tc-tabs" aria-label="My retainers">
                <a href="/retainers/listings">"My listings"</a>
                <a href="/retainers/undercuts">"Undercuts"</a>
                <a href="/retainers/edit" aria-current="true">"Manage"</a>
            </nav>
        </div>
        if !status.is_empty(){<p class="tc-note" role="status">(status)</p>}
        <div id="tc-manage">
            <section class="tc-preference" id="tc-following">
                <div class="tc-title"><h2>(tracking.len())" followed"</h2>
                    <div class="tc-links"><a class="tc-to-track" href="#tc-track">"Add a retainer"</a><a href="/profile#tc-linked">"Link a character"</a></div></div>
                if groups.is_empty(){
                    <p>"Search by name and world to start tracking prices and undercuts. You can add a character later."</p>
                }else{
                    <p>"Drag or use the arrows to match the order in game. Listings follow it."</p>
                }
                for (group,rows) in &groups{
                    let observed=group.as_ref().is_some_and(|c|c.is_unverified());
                    let order=rows.iter().map(|(o,_)|o.id.to_string()).collect::<Vec<_>>().join(",");
                    <h3>
                        if let Some(c)=group{
                            (c.name())<span>" · "(site.world(c.world_id()))</span>
                            if observed{<small>"In game · Unverified"</small>}
                        }else{"Unassigned"}
                    </h3>
                    <ol class="tc-roster">
                        for (index,(o,r)) in rows.iter().enumerate(){
                            let row=format!("tc-owner-{}",o.id);
                            <li id=(&row) data-owned=(o.id)>
                                if rows.len()>1{
                                    <form action=(ACTION) method="post" class="tc-position">
                                        <input type="hidden" name="viewer" value=(user.id)>
                                        <input type="hidden" name="id" value=(o.id)>
                                        <input type="hidden" name="order" value=(&order)>
                                        <input type="hidden" name="target" value="0">
                                        <button name="action" type="submit" value="up" disabled=(index==0) aria-label=(format!("Move {} up",r.name))>"↑"</button>
                                        <button name="action" type="submit" value="down" disabled=(index+1==rows.len()) aria-label=(format!("Move {} down",r.name))>"↓"</button>
                                    </form>
                                }
                                <a href=(format!("/retainers/listings/{}",r.id))>(&r.name)<small>(site.world(r.world_id))</small></a>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(format!("More for {} on {}",r.name,site.world(r.world_id)))></summary>
                                    <div>
                                        <a href=(format!("/retainers/undercuts?retainer={}",r.id))>"See undercuts"</a>
                                        if !characters.is_empty() || o.character_id.is_some(){
                                            <form class="tc-assign" method="post" action=(ACTION)>
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="id" value=(o.id)>
                                                <label>"Belongs to"
                                                    <select name="character" aria-label=(format!("Character for {} on {}",r.name,site.world(r.world_id)))>
                                                        <option value="0">(if observed{"Observed character"}else{"No character"})</option>
                                                        for c in &characters{
                                                            <option value=(c.id) selected=(Some(c.id)==o.character_id)>(&c.first_name)" "(&c.last_name)" · "(site.world(c.world_id))</option>
                                                        }
                                                    </select>
                                                </label>
                                                <button type="submit" name="action" value="assign" aria-label=(format!("Save character for {}",r.name))>"Save"</button>
                                            </form>
                                        }
                                        <details>
                                            <summary>"Stop following"</summary>
                                            <form method="post" action=(ACTION)>
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="id" value=(o.id)>
                                                <button type="submit" name="action" value="remove">"Confirm removal"</button>
                                            </form>
                                        </details>
                                    </div>
                                </details>
                            </li>
                        }
                    </ol>
                }
            </section>
            <section id="tc-track" class="tc-preference">
                <h2>"Add a retainer"</h2>
                <form class="tc-controls" action="/retainers/edit#tc-track" method="get">
                    <label>"Name starts with"<input type="search" required="required" name="q" value=(name) maxlength="40"></label>
                    <label>"World"
                        <select name="world" data-place="true">
                            <option value="">"All worlds"</option>
                            world_options(site:site,selected:world.map(|w|w.name.as_str()).unwrap_or(""))
                        </select>
                    </label>
                    <button>"Search"</button>
                </form>
                if !name.is_empty(){
                    if matches.is_empty(){<p>"No retainers found. Check the spelling or try another world."</p>}
                    if matches.len()>25{<p>"First 25 results. Add a world or more letters to narrow the search."</p>}
                    <ul class="tc-char-list">
                        for r in matches.iter().take(25){
                            <li>
                                <a href=(format!("/retainers/listings/{}",r.id))>(&r.name)<small>(site.world(r.world_id))</small></a>
                                if tracking.contains(&r.id){<span class="tc-dim">"Tracked"</span>}
                                else {
                                    <form method="post" action=(ACTION)>
                                        <input type="hidden" name="viewer" value=(user.id)>
                                        <input type="hidden" name="id" value=(r.id)>
                                        <input type="hidden" name="q" value=(name)>
                                        <input type="hidden" name="world" value=(q.get("world"))>
                                        <button type="submit" name="action" value="track" aria-label=(format!("Track {} on {}",r.name,site.world(r.world_id)))>"Track"</button>
                                    </form>
                                }
                            </li>
                        }
                    </ul>
                }
                <p>"Only retainers seen on a market board appear in search. "<a href="/plugin">"Manage in-game imports →"</a></p>
            </section>
        </div>
    }.single().await.ok()?.render(cx);
    Some(site.page(title.into(), description.into(), content))
}

#[derive(serde::Deserialize)]
pub(crate) struct Change {
    viewer: u64,
    id: i32,
    action: String,
    character: Option<i32>,
    target: Option<i32>,
    order: Option<String>,
    q: Option<String>,
    world: Option<String>,
}

// Re-read the current, owner-scoped group. A stale page cannot move a
// retainer between characters or overwrite an intervening change of order.
async fn reorder(state: &WebState, owner: i64, form: &Change) -> Option<&'static str> {
    let data = state.db.website_retainers(owner).await.ok()?;
    let mut ids = data
        .retainers
        .iter()
        .find(|(_, rows)| rows.iter().any(|(o, _)| o.id == form.id))?
        .1
        .iter()
        .map(|(o, _)| o.id)
        .collect::<Vec<_>>();
    let supplied = form.order.as_deref()?;
    if ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",") != supplied {
        return Some("stale");
    }
    let from = ids.iter().position(|i| *i == form.id)?;
    let to = match form.action.as_str() {
        "up" => from.checked_sub(1)?,
        "down" if from + 1 < ids.len() => from + 1,
        "move" => ids.iter().position(|i| Some(*i) == form.target)?,
        _ => return None,
    };
    ids.remove(from);
    ids.insert(to, form.id);
    let order = ids
        .into_iter()
        .enumerate()
        .map(|(index, id)| (id, Some(index as i32)))
        .collect::<Vec<_>>();
    state.db.set_retainer_order(owner, &order).await.ok()?;
    Some("reordered")
}

pub(crate) async fn update(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    headers: HeaderMap,
    Form(form): Form<Change>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if form.viewer != user.id {
        return Redirect::to("/retainers/edit?status=changed").into_response();
    }
    if form.id <= 0 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let owner = user.id as i64;
    let id = form.id;
    let status = match form.action.as_str() {
        "track" => web::claim_retainer(State(state.db), State(state.event_senders), Path(id), user)
            .await
            .ok()
            .map(|_| "tracked"),
        "remove" => {
            web::unclaim_retainer(State(state.db), State(state.event_senders), Path(id), user)
                .await
                .ok()
                .map(|_| "removed")
        }
        "assign" if form.character.is_some_and(|c| c >= 0) => {
            let character = form.character.filter(|c| *c > 0);
            state
                .db
                .assign_retainer_character(owner, id, character)
                .await
                .ok()
                .map(|_| "assigned")
        }
        "up" | "down" | "move" => reorder(&state, owner, &form).await,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    }
    .unwrap_or("error");
    let mut url = format!("/retainers/edit?status={status}");
    if status == "tracked" {
        let parameters = form_urlencoded::Serializer::new(String::new())
            .append_pair(
                "q",
                form.q
                    .as_deref()
                    .filter(|s| s.len() <= 160)
                    .unwrap_or_default(),
            )
            .append_pair(
                "world",
                form.world
                    .as_deref()
                    .filter(|w| w.len() <= 80)
                    .unwrap_or_default(),
            )
            .finish();
        url.push_str(&format!("&{parameters}#tc-track"));
    } else if matches!(status, "assigned" | "reordered") {
        url.push_str(&format!("#tc-owner-{id}"));
    }
    Redirect::to(&url).into_response()
}
