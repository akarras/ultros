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
    response::{IntoResponse, Response},
};

const ACTION: &str = "/market-beta/retainers";

pub(in crate::topcoat) async fn render(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = if is_en {
        "Manage retainers"
    } else {
        td_string!(locale, retainers_edit_title)
    };
    let description = if is_en {
        "Track your retainers, set their order and group them by character."
    } else {
        td_string!(locale, retainers_base_path_description)
    };
    let Some(user) = user else {
        let blank_title = if is_en {
            "Find your retainers"
        } else {
            td_string!(locale, retainers_empty_title)
        };
        let blank_body = if is_en {
            "Search by name, set their order and group them by character."
        } else {
            td_string!(locale, retainers_empty_body)
        };
        let sign_in_label = td_string!(locale, sign_in_discord);
        return Some(site.page(
            title.into(),
            description.into(),
            markup! {
                <div class="tc-title"><h1>(title)</h1></div>
                (blank(
                    "FaUserTieSolid",
                    blank_title,
                    blank_body,
                    &site.query.login_to("/retainers/edit"),
                    sign_in_label,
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
        "tracked" => {
            if is_en {
                "Retainer added."
            } else {
                td_string!(locale, retainers_add_title)
            }
        }
        "removed" => {
            if is_en {
                "Retainer removed from your tracked listings."
            } else {
                td_string!(locale, retainers_unclaim)
            }
        }
        "assigned" => {
            if is_en {
                "Character assignment updated."
            } else {
                td_string!(locale, retainers_assign_character)
            }
        }
        "reordered" => {
            if is_en {
                "Retainer order saved."
            } else {
                td_string!(locale, a11y_order_updated)
            }
        }
        "changed" => {
            if is_en {
                "The signed-in account changed. Check the account name and try again."
            } else {
                td_string!(locale, list_account_changed_help)
            }
        }
        "stale" => {
            if is_en {
                "Your retainers changed in another tab. Check the current order and try again."
            } else {
                td_string!(locale, list_account_changed_help)
            }
        }
        "error" => {
            if is_en {
                "Couldn’t save this change. Review the current assignments and try again."
            } else {
                td_string!(locale, retainers_assign_error)
            }
        }
        _ => "",
    };
    let tabs_aria = if is_en {
        "My retainers"
    } else {
        td_string!(locale, retainers_title)
    };
    let listings_tab = if is_en {
        "My listings"
    } else {
        td_string!(locale, retainers_all_listings_tab)
    };
    let undercuts_tab = td_string!(locale, retainers_undercuts_tab);
    let manage_tab = if is_en {
        "Manage"
    } else {
        td_string!(locale, retainers_edit_tab)
    };
    let add_retainer_label = if is_en {
        "Add a retainer"
    } else {
        td_string!(locale, retainers_add_title)
    };
    let link_char_label = if is_en {
        "Link a character"
    } else {
        td_string!(locale, add_character)
    };
    let unassigned_label = td_string!(locale, retainers_unassigned);
    let move_up_label = td_string!(locale, a11y_move_up);
    let move_down_label = td_string!(locale, a11y_move_down);
    let see_undercuts = if is_en {
        "See undercuts"
    } else {
        td_string!(locale, retainers_undercuts_tab)
    };
    let belongs_to = if is_en {
        "Belongs to"
    } else {
        td_string!(locale, retainers_assign_character)
    };
    let no_char_label = td_string!(locale, retainers_no_character);
    let save_label = td_string!(locale, save);
    let unclaim_label = if is_en {
        "Stop following"
    } else {
        td_string!(locale, retainers_unclaim)
    };
    let confirm_remove = if is_en {
        "Confirm removal"
    } else {
        td_string!(locale, retainers_unclaim)
    };
    let search_name_label = if is_en {
        "Name starts with"
    } else {
        td_string!(locale, retainers_search_placeholder)
    };
    let world_label = td_string!(locale, world);
    let all_worlds_label = if is_en {
        "All worlds"
    } else {
        td_string!(locale, chart_filter_all)
    };
    let search_btn = td_string!(locale, search);
    let no_found = if is_en {
        "No retainers found. Check the spelling or try another world."
    } else {
        td_string!(locale, retainers_no_found)
    };
    let tracked_badge = if is_en {
        "Tracked"
    } else {
        td_string!(locale, retainers_owned)
    };
    let track_btn = if is_en {
        "Track"
    } else {
        td_string!(locale, retainers_claim)
    };
    let cx = &Cx::new();
    let content = view! {
        <div class="tc-title">
            <h1>(title)</h1>
            <nav class="tc-tabs" aria-label=(tabs_aria)>
                <a href=(q.nav("/retainers/listings"))>(listings_tab)</a>
                <a href=(q.nav("/retainers/undercuts"))>(undercuts_tab)</a>
                <a href=(q.nav("/retainers/edit")) aria-current="true">(manage_tab)</a>
            </nav>
        </div>
        if !status.is_empty(){<p class="tc-note" role="status">(status)</p>}
        <div id="tc-manage">
            <section class="tc-preference" id="tc-following">
                <div class="tc-title"><h2>(site.gil(tracking.len() as i64))(if is_en { " followed" } else { "" })</h2>
                    <div class="tc-links"><a class="tc-to-track" href="#tc-track">(add_retainer_label)</a><a href=(q.nav("/profile#tc-linked"))>(link_char_label)</a></div></div>
                if groups.is_empty(){
                    <p>(if is_en { "Search by name and world to start tracking prices and undercuts. You can add a character later." } else { td_string!(locale, retainers_add_to_start) })</p>
                }else if is_en {
                    <p>"Drag or use the arrows to match the order in game. Listings follow it."</p>
                }
                for (group,rows) in &groups{
                    let observed=group.as_ref().is_some_and(|c|c.is_unverified());
                    let order=rows.iter().map(|(o,_)|o.id.to_string()).collect::<Vec<_>>().join(",");
                    <h3>
                        if let Some(c)=group{
                            (c.name())<span>" · "(site.world(c.world_id()))</span>
                            if observed{<small>"In game · Unverified"</small>}
                        }else{(unassigned_label)}
                    </h3>
                    <ol class="tc-roster">
                        for (index,(o,r)) in rows.iter().enumerate(){
                            let row=format!("tc-owner-{}",o.id);
                            <li id=(&row) data-owned=(o.id)>
                                if rows.len()>1{
                                    <form action=(ACTION) method="post" class="tc-position">
                                        (q.lang_field())
                                        <input type="hidden" name="viewer" value=(user.id)>
                                        <input type="hidden" name="id" value=(o.id)>
                                        <input type="hidden" name="order" value=(&order)>
                                        <input type="hidden" name="target" value="0">
                                        <button name="action" type="submit" value="up" disabled=(index==0) aria-label=(if is_en { format!("Move {} up",r.name) } else { format!("{move_up_label}: {}",r.name) })>"↑"</button>
                                        <button name="action" type="submit" value="down" disabled=(index+1==rows.len()) aria-label=(if is_en { format!("Move {} down",r.name) } else { format!("{move_down_label}: {}",r.name) })>"↓"</button>
                                    </form>
                                }
                                <a href=(q.nav(format!("/retainers/listings/{}",r.id)))>(&r.name)<small>(site.world(r.world_id))</small></a>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(if is_en { format!("More for {} on {}",r.name,site.world(r.world_id)) } else { format!("{} · {}",r.name,site.world(r.world_id)) })></summary>
                                    <div>
                                        <a href=(q.nav(format!("/retainers/undercuts?retainer={}",r.id)))>(see_undercuts)</a>
                                        if !characters.is_empty() || o.character_id.is_some(){
                                            <form class="tc-assign" method="post" action=(ACTION)>
                                                (q.lang_field())
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="id" value=(o.id)>
                                                <label>(belongs_to)
                                                    <select name="character" aria-label=(format!("{belongs_to}: {}",r.name))>
                                                        <option value="0">(if observed && is_en {"Observed character"}else{no_char_label})</option>
                                                        for c in &characters{
                                                            <option value=(c.id) selected=(Some(c.id)==o.character_id)>(&c.first_name)" "(&c.last_name)" · "(site.world(c.world_id))</option>
                                                        }
                                                    </select>
                                                </label>
                                                <button type="submit" name="action" value="assign" aria-label=(format!("{save_label}: {}",r.name))>(save_label)</button>
                                            </form>
                                        }
                                        <details>
                                            <summary>(unclaim_label)</summary>
                                            <form method="post" action=(ACTION)>
                                                (q.lang_field())
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="id" value=(o.id)>
                                                <button type="submit" name="action" value="remove">(confirm_remove)</button>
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
                <h2>(add_retainer_label)</h2>
                <form class="tc-controls" action="/retainers/edit#tc-track" method="get">
                    (q.lang_field())
                    <label>(search_name_label)<input type="search" required="required" name="q" value=(name) maxlength="40"></label>
                    <label>(world_label)
                        <select name="world" data-place="true">
                            <option value="">(all_worlds_label)</option>
                            world_options(site:site,selected:world.map(|w|w.name.as_str()).unwrap_or(""))
                        </select>
                    </label>
                    <button>(search_btn)</button>
                </form>
                if !name.is_empty(){
                    if matches.is_empty(){<p>(no_found)</p>}
                    if matches.len()>25{<p>"First 25 results. Add a world or more letters to narrow the search."</p>}
                    <ul class="tc-char-list">
                        for r in matches.iter().take(25){
                            <li>
                                <a href=(q.nav(format!("/retainers/listings/{}",r.id)))>(&r.name)<small>(site.world(r.world_id))</small></a>
                                if tracking.contains(&r.id){<span class="tc-dim">(tracked_badge)</span>}
                                else {
                                    <form method="post" action=(ACTION)>
                                        (q.lang_field())
                                        <input type="hidden" name="viewer" value=(user.id)>
                                        <input type="hidden" name="id" value=(r.id)>
                                        <input type="hidden" name="q" value=(name)>
                                        <input type="hidden" name="world" value=(q.get("world"))>
                                        <button type="submit" name="action" value="track" aria-label=(if is_en { format!("Track {} on {}",r.name,site.world(r.world_id)) } else { format!("{track_btn}: {} ({})",r.name,site.world(r.world_id)) })>(track_btn)</button>
                                    </form>
                                }
                            </li>
                        }
                    </ul>
                }
                if is_en {
                    <p>"Only retainers seen on a market board appear in search. "<a href="/plugin">"Manage in-game imports →"</a></p>
                } else {
                    <p><a href="/plugin">(td_string!(locale, plugin_heading))" →"</a></p>
                }
            </section>
        </div>
    }.single().await.ok()?.render(cx);
    Some(site.page(title.into(), description.into(), content))
}

#[derive(serde::Deserialize)]
pub(crate) struct Change {
    lang: Option<String>,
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
        return shell::form_redirect("/retainers/edit?status=changed", form.lang.as_deref())
            .into_response();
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
    shell::form_redirect(&url, form.lang.as_deref()).into_response()
}
