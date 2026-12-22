//! Account management uses the same authenticated identity, character service
//! and account revocation as the full client. Forms work with scripting off.
use super::*;
use crate::web::{self, oauth::AuthDiscordUser};
use axum::{
    Form,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::PrivateCookieJar;
use ultros_app::workspace::DALAMUD_COOKIE;

const ACTION: &str = "/market-beta/profile";

pub(super) async fn render(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let title = "My profile";
    let description = "Manage your characters, retainers and Ultros account.";
    let Some(user) = user else {
        let content = markup! {
            <section id="tc-profile">
                <div class="tc-title"><h1>(title)</h1></div>
                (blank(
                    "BsPerson",
                    "Your characters in one place",
                    "Link your characters, follow their retainers and manage your account.",
                    "/login?next=/profile",
                    "Sign in with Discord",
                ))
            </section>
        };
        return Some(site.page(title.into(), description.into(), content));
    };
    let owner = user.id as i64;
    let name = site.query.get("find").trim();
    let valid = (2..=40).contains(&name.chars().count()) && !name.contains(char::is_control);
    let db = &site.state.db;
    let (claimed, summary, followed, results) = tokio::join!(
        db.get_all_characters_for_discord_user(owner),
        db.user_gil_overview(owner),
        db.website_retainers(owner),
        async {
            if !valid {
                return None;
            }
            web::search_lodestone_characters(name, &site.state.world_cache)
                .await
                .ok()
        }
    );
    let mut characters = claimed
        .ok()?
        .into_iter()
        .filter_map(|(_, c)| c)
        .collect::<Vec<_>>();
    characters.sort_by(|a, b| {
        (&a.first_name, &a.last_name, a.world_id).cmp(&(&b.first_name, &b.last_name, b.world_id))
    });
    let summary = summary.ok().filter(|gil| gil.has_data);
    let summary = summary.as_ref();
    // What each character has to its name, when we know.
    let followed = followed.map(|rows| rows.retainers).unwrap_or_default();
    let holdings = |id: i32| {
        let mut facts = Vec::new();
        let count = followed
            .iter()
            .flat_map(|(_, rows)| rows)
            .filter(|(owned, _)| owned.character_id == Some(id))
            .count();
        if count > 0 {
            facts.push(format!(
                "{count} retainer{}",
                if count == 1 { "" } else { "s" }
            ));
        }
        let wallet = summary.and_then(|gil| {
            gil.characters
                .iter()
                .find(|c| c.claimed_character_id == Some(id) && c.last_observed_at.is_some())
        });
        if let Some(wallet) = wallet {
            facts.push(format!("{} gil", gil(wallet.total_gil)));
        }
        facts.join(" · ")
    };
    let status = match site.query.get("status") {
        "linked" => "Character linked to your profile.",
        "removed" => "Character unlinked from your profile.",
        "changed" => "The signed-in account changed. Check the name above and try again.",
        "unavailable" => "Couldn’t update your account. Please try again.",
        _ => "",
    };
    let content = markup! {
        <section id="tc-profile">
            <div class="tc-title">
                <div class="tc-who"><span class="tc-initial" aria-hidden="true">(community::initial(&user.username))</span><h1>(&user.username)</h1></div>
                <nav class="tc-controls" aria-label="Account tools">
                    <a href="/retainers/listings">"Retainers"</a><a href="/groups">"Groups"</a><a href="/settings">"Settings"</a>
                </nav>
            </div>
            if !status.is_empty(){ <p role="status" class="tc-notice">(status)</p> }
            if let Some(s)=summary {
                <section data-testid="profile-gil-summary" aria-label="Gil balance">
                    <div class="tc-verdict">
                        <p><strong class="tc-gil">(gil(s.total_gil))</strong>(gil_note(s))</p>
                        <div class="tc-actions"><a class="tc-button" href="/profile/gil">"Gil history"</a></div>
                    </div>
                    <dl class="tc-stats">
                        for (label,amount) in [("Last 24 hours",s.net_24h),("Last 7 days",s.net_7d),("Last 30 days",s.net_30d)]{
                            <div><dt>(label)</dt><dd class=(wallet::money_style(amount))>(wallet::signed(amount))</dd></div>
                        }
                        <div><dt>"On hand"</dt><dd class="tc-gil">(gil(s.pocket_gil))</dd></div>
                        <div><dt>"With retainers"</dt><dd class="tc-gil">(gil(s.retainer_gil))</dd></div>
                    </dl>
                </section>
            }else if cookie(site.headers,DALAMUD_COOKIE).as_deref()==Some("true"){
                <p class="tc-note"><a href="/plugin">"Connect the Ultros plug-in"</a>" to track your "<a href="/profile/gil">"gil history"</a>"."</p>
            }
            <section id="tc-linked">
                <div class="tc-title"><h2>(if characters.is_empty(){"Characters"}else if characters.len()==1{"1 linked character"}else{"Linked characters"})</h2></div>
                if !characters.is_empty(){
                    <ul class="tc-char-list tc-cards">
                        for c in &characters{
                            <li>
                                <span class="tc-initial" aria-hidden="true">(community::initial(&c.first_name))</span>
                                <div>
                                    <strong>(&c.first_name)" "(&c.last_name)</strong>
                                    <small>(site.world(c.world_id))</small>
                                    {
                                        let facts = holdings(c.id);
                                        if !facts.is_empty() { <small>(facts)</small> }
                                    }
                                </div>
                                <details class="tc-menu" name="row-menu">
                                    <summary aria-label=(format!("More for {} {}",c.first_name,c.last_name))></summary>
                                    <div>
                                        <a href=(format!("https://na.finalfantasyxiv.com/lodestone/character/{}/",c.id)) rel="noreferrer">"Open on the Lodestone ↗︎"</a>
                                        <a href="/retainers/edit">"Manage retainers"</a>
                                        <details>
                                            <summary>"Unlink"</summary>
                                            <form action=(ACTION) method="post">
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="character" value=(c.id)>
                                                <button name="action" value="unlink" type="submit">"Confirm unlink"</button>
                                            </form>
                                        </details>
                                    </div>
                                </details>
                            </li>
                        }
                    </ul>
                }
                <form id="tc-character-find" class="tc-controls" action="/profile#tc-character-find" method="get">
                    <label>(if characters.is_empty(){"Find your character"}else{"Add another character"})<input name="find" type="search" minlength="2" maxlength="40" required="required" placeholder="First and last name" value=(name)></label>
                    <button type="submit">"Search Lodestone"</button>
                    if !name.is_empty(){<a href="/profile#tc-character-find">"Clear"</a>}
                    <p>"Linking groups your retainers under the character. It doesn’t verify ownership or change anything in game."</p>
                </form>
                if !name.is_empty(){
                    if !valid{ <p role="alert">"Enter between 2 and 40 characters."</p> }
                    else if let Some(rows)=results{
                        if rows.is_empty(){ <p>"No matches. Check the spelling and try again."</p> }
                        else {
                            <h3>"Search results"</h3>
                            <ul class="tc-char-list" id="tc-profile-results">
                                for c in rows{
                                    <li>
                                        <a href=(format!("https://na.finalfantasyxiv.com/lodestone/character/{}/",c.id)) rel="noreferrer">(c.first_name.as_str())" "(c.last_name.as_str())<small>(site.world(c.world_id))" · Lodestone ↗︎"</small></a>
                                        if characters.iter().any(|linked|linked.id==c.id){<span class="tc-dim">"Linked"</span>}
                                        else{
                                            <form action=(ACTION) method="post">
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="character" value=(c.id)>
                                                <button type="submit" name="action" value="link" aria-label=(format!("Link {} {} on {}",c.first_name,c.last_name,site.world(c.world_id)))>"Link"</button>
                                            </form>
                                        }
                                    </li>
                                }
                            </ul>
                        }
                    }else{ <p role="alert">"Lodestone search is unavailable. Please try again."</p> }
                }
            </section>
            <details id="tc-account-delete" data-testid="delete-account">
                <summary>"Delete my Ultros account"</summary>
                <p>"This permanently deletes your Ultros account and its associated data. You can’t undo this. Your Discord and FFXIV accounts stay intact."</p>
                <form method="post" action=(ACTION) class="tc-controls" autocomplete="off">
                    <input type="hidden" name="viewer" value=(user.id)>
                    <label>"Type DELETE to confirm"<input name="confirm" required="required" pattern="DELETE" autocomplete="off" spellcheck="false"></label>
                    <button type="submit" value="delete" name="action">"Permanently delete account"</button>
                </form>
            </details>
        </section>
    };
    Some(site.page(title.into(), description.into(), content))
}

fn gil_note(gil: &ultros_api_types::gil::GilOverview) -> String {
    let people = gil
        .characters
        .iter()
        .filter(|c| c.last_observed_at.is_some())
        .count();
    let amount = super::gil(gil.net_7d.unsigned_abs());
    let week = match gil.net_7d {
        0 => "No change this week".into(),
        1.. => format!("Up {amount} this week"),
        _ => format!("Down {amount} this week"),
    };
    let plural = if people == 1 { "" } else { "s" };
    format!("{week}, over {people} character{plural}.")
}

#[derive(serde::Deserialize)]
pub(crate) struct AccountForm {
    viewer: u64,
    action: String,
    character: Option<i32>,
    confirm: Option<String>,
}

pub(crate) async fn update(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    jar: PrivateCookieJar,
    headers: HeaderMap,
    Form(form): Form<AccountForm>,
) -> Response {
    if !Rollout::configured().selected(&headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if form.viewer != user.id {
        return Redirect::to("/profile?status=changed").into_response();
    }
    let owner = user.id as i64;
    let failure = "/profile?status=unavailable";
    let location = match (form.action.as_str(), form.character) {
        ("link", Some(id)) if id > 0 => {
            if state
                .character_claim
                .claim_character(id as u32, owner)
                .await
                .is_ok()
            {
                "/profile?status=linked"
            } else {
                failure
            }
        }
        ("unlink", Some(id)) if id > 0 => {
            if matches!(state.db.delete_owned_character(owner, id).await, Ok(1)) {
                "/profile?status=removed"
            } else {
                failure
            }
        }
        ("delete", None) if form.confirm.as_deref() == Some("DELETE") => {
            if let Ok((jar, _)) = web::delete_user(
                user,
                State(state.user_cache),
                State(state.oauth_config),
                State(state.db),
                State(state.event_senders),
                jar,
            )
            .await
            {
                return (jar, Redirect::to("/")).into_response();
            }
            failure
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    Redirect::to(location).into_response()
}
