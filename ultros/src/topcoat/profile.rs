//! Account management uses the same authenticated identity, character service
//! and account revocation as the full client. Forms work with scripting off.
use super::*;
use crate::web::{self, error::ApiError, oauth::AuthDiscordUser};
use axum::{
    Form,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use axum_extra::extract::PrivateCookieJar;
use ultros_app::{
    i18n::{Locale, td_string},
    workspace::DALAMUD_COOKIE,
};

const ACTION: &str = "/market-beta/profile";

pub(super) async fn render(site: &Site<'_>, user: Option<&UserData>) -> Option<Page> {
    let locale = site.locale;
    let is_en = locale == Locale::en;
    let title = if is_en {
        "My profile"
    } else {
        td_string!(locale, profile)
    };
    let description = if is_en {
        "Manage your characters, retainers and Ultros account."
    } else {
        td_string!(locale, profile_settings)
    };
    let Some(user) = user else {
        let blank_title = if is_en {
            "Your characters in one place"
        } else {
            td_string!(locale, characters)
        };
        let blank_detail = if is_en {
            "Link your characters, follow their retainers and manage your account."
        } else {
            td_string!(locale, profile_settings)
        };
        let sign_in_label = td_string!(locale, sign_in_discord);
        let content = markup! {
            <section id="tc-profile">
                <div class="tc-title"><h1>(title)</h1></div>
                (blank(
                    "BsPerson",
                    blank_title,
                    blank_detail,
                    &site.query.login_to("/profile"),
                    sign_in_label,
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
    let gil_unit = td_string!(locale, grid_unit_gil);
    let retainers_noun = td_string!(locale, retainers);
    let holdings = |id: i32| {
        let mut facts = Vec::new();
        let count = followed
            .iter()
            .flat_map(|(_, rows)| rows)
            .filter(|(owned, _)| owned.character_id == Some(id))
            .count();
        if count > 0 {
            if is_en {
                facts.push(format!(
                    "{count} retainer{}",
                    if count == 1 { "" } else { "s" }
                ));
            } else {
                facts.push(format!("{count} {retainers_noun}"));
            }
        }
        let wallet = summary.and_then(|gil| {
            gil.characters
                .iter()
                .find(|c| c.claimed_character_id == Some(id) && c.last_observed_at.is_some())
        });
        if let Some(wallet) = wallet {
            facts.push(format!("{} {gil_unit}", site.gil(wallet.total_gil)));
        }
        facts.join(" · ")
    };
    let status = match site.query.get("status") {
        "linked" => {
            if is_en {
                "Character linked to your profile."
            } else {
                td_string!(locale, add_character)
            }
        }
        "removed" => {
            if is_en {
                "Character unlinked from your profile."
            } else {
                td_string!(locale, settings_remove_character_aria)
            }
        }
        "changed" => {
            if is_en {
                "The signed-in account changed. Check the name above and try again."
            } else {
                td_string!(locale, list_account_changed_help)
            }
        }
        "unavailable" => {
            if is_en {
                "Couldn’t update your account. Please try again."
            } else {
                td_string!(locale, delete_account_error)
            }
        }
        _ => "",
    };
    let nav_aria = if is_en {
        "Account tools"
    } else {
        td_string!(locale, account)
    };
    let retainers_link = td_string!(locale, retainers);
    let groups_link = td_string!(locale, groups);
    let settings_link = td_string!(locale, settings);
    let gil_aria = if is_en {
        "Gil balance"
    } else {
        td_string!(locale, gil_profile_heading)
    };
    let gil_history_label = if is_en {
        "Gil history"
    } else {
        td_string!(locale, gil_profile_view_dashboard)
    };
    let label_24h = if is_en {
        "Last 24 hours"
    } else {
        td_string!(locale, gil_range_24h)
    };
    let label_7d = if is_en {
        "Last 7 days"
    } else {
        td_string!(locale, gil_range_7d)
    };
    let label_30d = if is_en {
        "Last 30 days"
    } else {
        td_string!(locale, gil_range_30d)
    };
    let on_hand_label = if is_en {
        "On hand"
    } else {
        td_string!(locale, gil_col_pocket)
    };
    let with_retainers_label = if is_en {
        "With retainers"
    } else {
        td_string!(locale, gil_col_retainers)
    };
    let characters_heading = if is_en {
        if characters.is_empty() {
            "Characters"
        } else if characters.len() == 1 {
            "1 linked character"
        } else {
            "Linked characters"
        }
    } else {
        td_string!(locale, characters)
    };
    let lodestone_link_label = if is_en {
        "Open on the Lodestone ↗︎"
    } else {
        "Lodestone ↗︎"
    };
    let manage_retainers_label = if is_en {
        "Manage retainers"
    } else {
        td_string!(locale, retainers_edit_title)
    };
    let unlink_label = if is_en {
        "Unlink"
    } else {
        td_string!(locale, settings_remove_character_aria)
    };
    let confirm_unlink_label = if is_en {
        "Confirm unlink"
    } else {
        td_string!(locale, delete)
    };
    let find_char_label = if is_en {
        if characters.is_empty() {
            "Find your character"
        } else {
            "Add another character"
        }
    } else {
        td_string!(locale, search_character)
    };
    let find_char_placeholder = if is_en {
        "First and last name"
    } else {
        td_string!(locale, enter_character_name)
    };
    let search_lodestone_btn = if is_en {
        "Search Lodestone"
    } else {
        td_string!(locale, search_character)
    };
    let clear_label = if is_en {
        "Clear"
    } else {
        td_string!(locale, clear_all)
    };
    let search_results_heading = if is_en {
        "Search results"
    } else {
        td_string!(locale, search_results)
    };
    let no_matches_msg = if is_en {
        "No matches. Check the spelling and try again."
    } else {
        td_string!(locale, no_characters_found)
    };
    let linked_badge = if is_en {
        "Linked"
    } else {
        td_string!(locale, gil_claimed_badge)
    };
    let link_btn = if is_en {
        "Link"
    } else {
        td_string!(locale, claim)
    };
    let lodestone_unavailable = if is_en {
        "Lodestone search is unavailable. Please try again."
    } else {
        td_string!(locale, failed_to_load_characters)
    };
    let delete_summary = if is_en {
        "Delete my Ultros account"
    } else {
        td_string!(locale, delete_account)
    };
    let delete_desc = if is_en {
        "This permanently deletes your Ultros account and its associated data. You can’t undo this. Your Discord and FFXIV accounts stay intact."
    } else {
        td_string!(locale, delete_account_desc)
    };
    let delete_confirm_label = if is_en {
        "Type DELETE to confirm".to_owned()
    } else {
        format!("{} (DELETE)", td_string!(locale, delete_account_confirm))
    };
    let delete_btn = if is_en {
        "Permanently delete account"
    } else {
        td_string!(locale, delete_my_account)
    };
    let content = markup! {
        <section id="tc-profile">
            <div class="tc-title">
                <div class="tc-who"><span class="tc-initial" aria-hidden="true">(community::initial(&user.username))</span><h1>(&user.username)</h1></div>
                <nav class="tc-controls" aria-label=(nav_aria)>
                    <a href=(site.query.nav("/retainers/listings"))>(retainers_link)</a><a href=(site.query.nav("/groups"))>(groups_link)</a><a href=(site.query.nav("/settings"))>(settings_link)</a>
                </nav>
            </div>
            if !status.is_empty(){ <p role="status" class="tc-notice">(status)</p> }
            if let Some(s)=summary {
                <section data-testid="profile-gil-summary" aria-label=(gil_aria)>
                    <div class="tc-verdict">
                        <p><strong class="tc-gil">(site.gil(s.total_gil))</strong>(gil_note(locale, s))</p>
                        <div class="tc-actions"><a class="tc-button" href=(site.query.nav("/profile/gil"))>(gil_history_label)</a></div>
                    </div>
                    <dl class="tc-stats">
                        for (label,amount) in [(label_24h,s.net_24h),(label_7d,s.net_7d),(label_30d,s.net_30d)]{
                            <div><dt>(label)</dt><dd class=(wallet::money_style(amount))>(wallet::signed_in(locale, amount))</dd></div>
                        }
                        <div><dt>(on_hand_label)</dt><dd class="tc-gil">(site.gil(s.pocket_gil))</dd></div>
                        <div><dt>(with_retainers_label)</dt><dd class="tc-gil">(site.gil(s.retainer_gil))</dd></div>
                    </dl>
                </section>
            }else if cookie(site.headers,DALAMUD_COOKIE).as_deref()==Some("true"){
                if is_en {
                    <p class="tc-note"><a href="/plugin">"Connect the Ultros plug-in"</a>" to track your "<a href=(site.query.nav("/profile/gil"))>"gil history"</a>"."</p>
                } else {
                    <p class="tc-note"><a href="/plugin">(td_string!(locale, gil_profile_connect_plugin))</a>" · "<a href=(site.query.nav("/profile/gil"))>(td_string!(locale, gil_tracker_title))</a></p>
                }
            }
            <section id="tc-linked">
                <div class="tc-title"><h2>(characters_heading)</h2></div>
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
                                    <summary aria-label=(if is_en { format!("More for {} {}",c.first_name,c.last_name) } else { format!("{} {}",c.first_name,c.last_name) })></summary>
                                    <div>
                                        <a href=(format!("https://na.finalfantasyxiv.com/lodestone/character/{}/",c.id)) rel="noreferrer">(lodestone_link_label)</a>
                                        <a href=(site.query.nav("/retainers/edit"))>(manage_retainers_label)</a>
                                        <details>
                                            <summary>(unlink_label)</summary>
                                            <form action=(ACTION) method="post">
                                                (site.query.lang_field())
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="character" value=(c.id)>
                                                <button name="action" value="unlink" type="submit">(confirm_unlink_label)</button>
                                            </form>
                                        </details>
                                    </div>
                                </details>
                            </li>
                        }
                    </ul>
                }
                <form id="tc-character-find" class="tc-controls" action="/profile#tc-character-find" method="get">
                    (site.query.lang_field())
                    <label>(find_char_label)<input name="find" type="search" minlength="2" maxlength="40" required="required" placeholder=(find_char_placeholder) value=(name)></label>
                    <button type="submit">(search_lodestone_btn)</button>
                    if !name.is_empty(){<a href=(site.query.nav("/profile#tc-character-find"))>(clear_label)</a>}
                    if is_en {
                        <p>"Linking groups your retainers under the character. It doesn’t verify ownership or change anything in game."</p>
                    }
                </form>
                if !name.is_empty(){
                    if !valid{ <p role="alert">"Enter between 2 and 40 characters."</p> }
                    else if let Some(rows)=results{
                        if rows.is_empty(){ <p>(no_matches_msg)</p> }
                        else {
                            <h3>(search_results_heading)</h3>
                            <ul class="tc-char-list" id="tc-profile-results">
                                for c in rows{
                                    <li>
                                        <a href=(format!("https://na.finalfantasyxiv.com/lodestone/character/{}/",c.id)) rel="noreferrer">(c.first_name.as_str())" "(c.last_name.as_str())<small>(site.world(c.world_id))" · Lodestone ↗︎"</small></a>
                                        if characters.iter().any(|linked|linked.id==c.id){<span class="tc-dim">(linked_badge)</span>}
                                        else{
                                            <form action=(ACTION) method="post">
                                                (site.query.lang_field())
                                                <input type="hidden" name="viewer" value=(user.id)>
                                                <input type="hidden" name="character" value=(c.id)>
                                                <button type="submit" name="action" value="link" aria-label=(if is_en { format!("Link {} {} on {}",c.first_name,c.last_name,site.world(c.world_id)) } else { format!("{link_btn}: {} {} ({})",c.first_name,c.last_name,site.world(c.world_id)) })>(link_btn)</button>
                                            </form>
                                        }
                                    </li>
                                }
                            </ul>
                        }
                    }else{ <p role="alert">(lodestone_unavailable)</p> }
                }
            </section>
            <details id="tc-account-delete" data-testid="delete-account">
                <summary>(delete_summary)</summary>
                <p>(delete_desc)</p>
                <form method="post" action=(ACTION) class="tc-controls" autocomplete="off">
                    (site.query.lang_field())
                    <input type="hidden" name="viewer" value=(user.id)>
                    <label>(&delete_confirm_label)<input name="confirm" required="required" pattern="DELETE" autocomplete="off" spellcheck="false"></label>
                    <button type="submit" value="delete" name="action">(delete_btn)</button>
                </form>
            </details>
        </section>
    };
    Some(site.page(title.into(), description.into(), content))
}

fn gil_note(locale: Locale, overview: &ultros_api_types::gil::GilOverview) -> String {
    let people = overview
        .characters
        .iter()
        .filter(|c| c.last_observed_at.is_some())
        .count();
    if locale != Locale::en {
        return format!(
            " · {}",
            td_string!(locale, gil_profile_characters_tracked, count = people)
        );
    }
    let amount = i18n::gil_in(locale, overview.net_7d.unsigned_abs());
    let week = match overview.net_7d {
        0 => "No change this week".into(),
        1.. => format!("Up {amount} this week"),
        _ => format!("Down {amount} this week"),
    };
    let plural = if people == 1 { "" } else { "s" };
    format!("{week}, over {people} character{plural}.")
}

#[derive(serde::Deserialize)]
pub(crate) struct AccountForm {
    lang: Option<String>,
    viewer: u64,
    action: String,
    character: Option<i32>,
    confirm: Option<String>,
}

// This is a native form submission. Keep the API's cookie removals, but
// send an expired session back to the signed-out profile without replaying
// the submitted account action.
fn profile_auth_error(error: ApiError, lang: Option<&str>) -> Response {
    let rejection = error.into_response();
    if rejection.status() != StatusCode::UNAUTHORIZED {
        return rejection;
    }
    let mut response = (
        [(header::CACHE_CONTROL, "no-store")],
        shell::form_redirect("/profile", lang),
    )
        .into_response();
    for cookie in rejection.headers().get_all(header::SET_COOKIE) {
        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie.clone());
    }
    response
}

pub(crate) async fn update(
    State(state): State<WebState>,
    user: Result<AuthDiscordUser, ApiError>,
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
    let user = match user {
        Ok(user) => user,
        Err(error) => return profile_auth_error(error, form.lang.as_deref()),
    };
    if form.viewer != user.id {
        return shell::form_redirect("/profile?status=changed", form.lang.as_deref())
            .into_response();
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
                headers,
            )
            .await
            {
                return (jar, shell::form_redirect("/", form.lang.as_deref())).into_response();
            }
            failure
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    shell::form_redirect(location, form.lang.as_deref()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::oauth;
    use axum_extra::extract::cookie::Key;

    #[test]
    fn signed_out_profile_posts_return_to_sign_in_without_replaying_the_action() {
        let response = profile_auth_error(ApiError::NoAuthCookie, Some("ja"));
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], "/profile?lang=ja");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        let response = profile_auth_error(ApiError::BadRequest("bad request"), None);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(!response.headers().contains_key(header::LOCATION));
    }

    #[test]
    fn expired_profile_post_clears_both_session_cookies_on_redirect() {
        let key = Key::generate();
        let issued = PrivateCookieJar::new(key.clone())
            .add(oauth::discord_auth_cookie("expired".into()))
            .add(oauth::discord_auth_iat_cookie(1, &[0; 32]))
            .into_response();
        let mut headers = HeaderMap::new();
        for cookie in issued.headers().get_all(header::SET_COOKIE) {
            let pair = cookie.to_str().unwrap().split(';').next().unwrap();
            headers.append(header::COOKIE, pair.parse().unwrap());
        }
        let jar = PrivateCookieJar::from_headers(&headers, key);
        let response = profile_auth_error(ApiError::DiscordTokenInvalid(Box::new(jar)), None);
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], "/profile");
        let removals = response.headers().get_all(header::SET_COOKIE);
        for name in [oauth::DISCORD_AUTH_COOKIE, oauth::DISCORD_AUTH_IAT_COOKIE] {
            assert!(removals.iter().any(|cookie| {
                let value = cookie.to_str().unwrap();
                value.starts_with(&format!("{name}="))
                    && value.contains("Max-Age=0")
                    && value.contains("Path=/")
            }));
        }
    }
}
