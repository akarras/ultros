use axum::{
    extract::{FromRef, FromRequestParts, Query, State},
    http::request::Parts,
    response::Redirect,
};
use axum_extra::extract::{
    PrivateCookieJar,
    cookie::{Cookie, Key, SameSite},
};
use cookie::{CookieBuilder, time::Duration};
use oauth2::{
    AccessToken, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet,
    EndpointSet, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RevocationUrl, Scope,
    StandardRevocableToken, TokenResponse, TokenUrl, basic::BasicClient,
};
use poise::serenity_prelude::{self as serenity, Http};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::{
    collections::{HashMap, HashSet},
    fmt::{Display, Formatter},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{sync::RwLock, time::Instant};
use ultros_db::UltrosDb;

use super::error::{ApiError, WebError};
use crate::lists::{Actor, Origin};

#[derive(Serialize, Deserialize, Debug, Eq, PartialOrd, PartialEq, Hash)]
pub enum OAuthScope {
    /// allows your app to fetch data from a user's "Now Playing/Recently Played" list - requires Discord approval
    #[serde(rename = "activities.read")]
    ActivitiesRead,
    /// allows your app to update a user's activity - requires Discord approval (NOT REQUIRED FOR GAMESDK ACTIVITY MANAGER)
    #[serde(rename = "activities.write")]
    ActivitiesWrite,
    //	allows your app to read build data for a user's applications
    #[serde(rename = "applications.builds.read")]
    ApplicationBuildsRead,
    //	allows your app to upload/update builds for a user's applications - requires Discord approval
    #[serde(rename = "applications.builds.upload")]
    ApplicationBuildsUpload,
    //	allows your app to use Slash Commands in a guild
    #[serde(rename = "applications.commands")]
    ApplicationsCommands,
    //	allows your app to update its Slash Commands via this bearer token - client credentials grant only
    #[serde(rename = "applications.commands.update")]
    ApplicationsCommandsUpdate,
    //	allows your app to read entitlements for a user's applications
    #[serde(rename = "applications.entitlements")]
    ApplicationsEntitlements,
    //	allows your app to read and update store data (SKUs, store listings, achievements, etc.) for a user's applications
    #[serde(rename = "applications.store.update")]
    ApplicationsStoreUpdate,
    //	for oauth2 bots this puts the bot in the user's selected guild by default
    #[serde(rename = "bot")]
    Bot,
    //	allows /users/@me/connections to return linked third-party accounts
    #[serde(rename = "connections")]
    Connections,
    // enables /users/@me to return an email
    #[serde(rename = "email")]
    Email,
    //	allows your app to join users to a group dm
    #[serde(rename = "gdm.join")]
    GroupDmJoin,
    // allows /users/@me/guilds to return basic information about all of a user's guilds
    #[serde(rename = "guilds")]
    Guilds,
    // allows /guilds/{guild.id}/members/{user.id} to be used for joining users to a guild
    #[serde(rename = "guilds.join")]
    GuildsJoin,
    // allows /users/@me without email
    #[serde(rename = "identify")]
    Identify,
    // for local rpc server api access, this allows you to read messages from all client channels (otherwise restricted to channels/guilds your app creates)
    #[serde(rename = "messages.read")]
    MessagesRead,
    //	allows your app to know a user's friends and implicit relationships - requires Discord approval
    #[serde(rename = "relationships.read")]
    RelationshipsRead,
    // for local rpc server access, this allows you to control a user's local Discord client - requires Discord approval
    #[serde(rename = "rpc")]
    Rpc,
    // for local rpc server access, this allows you to update a user's activity - requires Discord approval
    #[serde(rename = "rpc.activities.write")]
    RpcActivitiesWrite,
    // for local rpc server access, this allows you to receive notifications pushed out to the user - requires Discord approval
    #[serde(rename = "rpc.notifications.read")]
    RpcNotificationsRead,
    // for local rpc server access, this allows you to read a user's voice settings and listen for voice events - requires Discord approval
    #[serde(rename = "rpc.voice.read")]
    RpcVoiceRead,
    // for local rpc server access, this allows you to update a user's voice settings - requires Discord approval
    #[serde(rename = "rpc.voice.write")]
    RpcVoiceWrite,
    //	this generates a webhook that is returned in the oauth token response for authorization code grants
    #[serde(rename = "webhook.incoming")]
    WebhookIncoming,
}

impl Display for OAuthScope {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let s = match self {
            OAuthScope::ActivitiesRead => "activities.read",
            OAuthScope::ActivitiesWrite => "activities.write",
            OAuthScope::ApplicationBuildsRead => "applications.builds.read",
            OAuthScope::ApplicationBuildsUpload => "applications.builds.upload",
            OAuthScope::ApplicationsCommands => "applications.commands",
            OAuthScope::ApplicationsCommandsUpdate => "applications.commands.update",
            OAuthScope::ApplicationsEntitlements => "applications.entitlements",
            OAuthScope::ApplicationsStoreUpdate => "applications.store.update",
            OAuthScope::Bot => "bot",
            OAuthScope::Connections => "connections",
            OAuthScope::Email => "email",
            OAuthScope::GroupDmJoin => "gdm.join",
            OAuthScope::Guilds => "guilds",
            OAuthScope::GuildsJoin => "guilds.join",
            OAuthScope::Identify => "identify",
            OAuthScope::MessagesRead => "messages.read",
            OAuthScope::RelationshipsRead => "relationships.read",
            OAuthScope::Rpc => "rpc",
            OAuthScope::RpcActivitiesWrite => "rpc.activities.write",
            OAuthScope::RpcNotificationsRead => "rpc.notifications.read",
            OAuthScope::RpcVoiceRead => "rpc.voice.read",
            OAuthScope::RpcVoiceWrite => "rpc.voice.write",
            OAuthScope::WebhookIncoming => "webhook.incoming",
        };
        write!(f, "{}", s)
    }
}

const LOGIN_NEXT_COOKIE: &str = "login_next";

/// The cookie the Discord OAuth access token is stored in.
pub(crate) const DISCORD_AUTH_COOKIE: &str = "discord_auth";

/// Companion cookie storing the Unix-millisecond issuance timestamp of the
/// current `discord_auth` session cookie. Kept separate from `discord_auth` so
/// N-1 replicas during rolling deploys continue reading `discord_auth` as a
/// bare OAuth access token without breaking.
pub(crate) const DISCORD_AUTH_IAT_COOKIE: &str = "discord_auth_iat";

/// Whether `discord_auth` is written with `Secure`.
///
/// Production is https-only, so the cookie is `Secure` there. The `test-auth`
/// build exists so the E2E harness can drive login over plain http, where a
/// `Secure` cookie is dropped on arrival — so that build, and only that build,
/// omits the flag. The write and the removal both read this one constant: a
/// removal that disagreed with the write here would be thrown away in exactly
/// the build where the write was kept.
const DISCORD_AUTH_SECURE: bool = !cfg!(feature = "test-auth");

/// The attributes every `discord_auth` cookie carries, applied by both the
/// write and the removal so the two cannot drift apart.
///
/// A browser files a stored cookie under `(name, domain, path)` alone.
/// `SameSite`, `Secure` and `HttpOnly` are not part of that key, but `Path`
/// is — so a removal that leaves `Path` off is matched against the *document's*
/// default path rather than the cookie's `/`. From `/` the delete happens to
/// land; from a nested route such as `/api/v1/list/5`, which is where
/// [`ApiError::DiscordTokenInvalid`] is answered, it does not, and an invalid
/// Discord token never clears — the user stays in a broken auth state until
/// they clear cookies by hand. Neither sets `Domain`, which leaves both
/// host-only for the serving host and keeps that half of the key matching too.
///
/// This is the server-side counterpart of the client-side fix in #1258.
fn set_discord_auth_attributes(cookie: &mut Cookie<'static>) {
    let debug_loopback =
        std::env::var("HOSTNAME").is_ok_and(|origin| super::plugin::loopback_debug_origin(&origin));
    cookie.set_secure(DISCORD_AUTH_SECURE && !debug_loopback);
    cookie.set_same_site(SameSite::Lax);
    cookie.set_http_only(true);
    cookie.set_path("/");
}

/// The cookie that stores `token` for a logged-in session.
pub(crate) fn discord_auth_cookie(token: String) -> Cookie<'static> {
    let mut cookie = Cookie::new(DISCORD_AUTH_COOKIE, token);
    set_discord_auth_attributes(&mut cookie);
    cookie.make_permanent();
    cookie
}

/// The cookie that tells a browser to drop the stored `discord_auth`.
///
/// Hand this to `CookieJar::remove` instead of a bare
/// `Cookie::from("discord_auth")`. `remove` calls [`Cookie::make_removal`] on
/// whatever it is given (cookie 0.18.2, `jar.rs:233`), which blanks the value
/// and back-dates the expiry but keeps only the attributes already on that
/// cookie — so they have to be put there first. A cookie read back out of the
/// jar is no substitute: a browser sends `Cookie:` name/value pairs with no
/// attributes at all, so the parsed cookie has an empty `Path` too.
pub(crate) fn discord_auth_removal_cookie() -> Cookie<'static> {
    let mut cookie = Cookie::new(DISCORD_AUTH_COOKIE, "");
    set_discord_auth_attributes(&mut cookie);
    cookie.make_removal();
    cookie
}

/// Companion issuance-timestamp cookie paired with `discord_auth`.
///
/// The value binds `<issued_at_millis>:<sha256_hex(token)>` inside the AEAD
/// `PrivateCookieJar` so a timestamp cookie from a fresh post-deletion login
/// cannot be replayed alongside an older, pre-deletion `discord_auth` token.
pub(crate) fn discord_auth_iat_cookie(
    issued_at_millis: i64,
    token_hash: &[u8; 32],
) -> Cookie<'static> {
    let hash_hex = ultros_db::auth_revocation::auth_token_hash_hex(token_hash);
    let mut cookie = Cookie::new(
        DISCORD_AUTH_IAT_COOKIE,
        format!("{issued_at_millis}:{hash_hex}"),
    );
    set_discord_auth_attributes(&mut cookie);
    cookie.make_permanent();
    cookie
}

/// Removal cookie matching [`discord_auth_iat_cookie`].
pub(crate) fn discord_auth_iat_removal_cookie() -> Cookie<'static> {
    let mut cookie = Cookie::new(DISCORD_AUTH_IAT_COOKIE, "");
    set_discord_auth_attributes(&mut cookie);
    cookie.make_removal();
    cookie
}

/// Extract the verified session issuance timestamp bound to
/// `expected_token_hash`. Missing, malformed, or mismatched-token cookies
/// fall back to the Unix epoch so they never bypass account-deletion checks.
pub(crate) fn cookie_issued_at(
    cookie_jar: &PrivateCookieJar,
    expected_token_hash: &[u8; 32],
) -> chrono::DateTime<chrono::Utc> {
    let epoch =
        || chrono::DateTime::<chrono::Utc>::from_timestamp(0, 0).expect("unix epoch is valid");
    let Some(raw) = cookie_jar.get(DISCORD_AUTH_IAT_COOKIE) else {
        return epoch();
    };
    let Some((millis_str, hash_hex)) = raw.value().split_once(':') else {
        return epoch();
    };
    let Some(bound_hash) = ultros_db::auth_revocation::parse_auth_token_hash_hex(hash_hex) else {
        return epoch();
    };
    if bound_hash != *expected_token_hash {
        return epoch();
    }
    millis_str
        .parse::<i64>()
        .ok()
        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
        .unwrap_or_else(epoch)
}

#[derive(Deserialize, Default)]
pub struct LoginParameters {
    next: Option<String>,
}

fn safe_login_next(next: Option<&str>) -> Option<String> {
    let next = next?.trim();
    if next.is_empty()
        || !next.starts_with('/')
        || next.starts_with("//")
        || next.contains('\\')
        || next.contains('\n')
        || next.contains('\r')
        || next.contains('\t')
        || next.contains(' ')
        || next.contains("://")
    {
        return None;
    }
    Some(next.to_string())
}

fn login_next_cookie(next: String) -> Cookie<'static> {
    CookieBuilder::new(LOGIN_NEXT_COOKIE, next)
        .same_site(SameSite::Lax)
        .secure(true)
        .http_only(true)
        .path("/")
        .max_age(Duration::minutes(10))
        .build()
}

fn set_login_next(cookies: PrivateCookieJar, next: Option<&str>) -> PrivateCookieJar {
    // A new login supersedes an abandoned one, even when it has no destination.
    let next = safe_login_next(next);
    let cookies = if next.as_deref() == Some("/plugin/verify") {
        cookies
    } else {
        cookies.remove(super::plugin::browser::clear_link_cookie())
    };
    match next {
        Some(next) => cookies.add(login_next_cookie(next)),
        None => cookies.remove(login_next_cookie(String::new())),
    }
}

pub async fn begin_login(
    cookies: PrivateCookieJar,
    State(config): State<DiscordAuthConfig>,
    Query(params): Query<LoginParameters>,
) -> (PrivateCookieJar, Redirect) {
    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();

    let cookies = set_login_next(cookies, params.next.as_deref());
    let cookies = cookies.add(
        CookieBuilder::new("pkce_challenge", pkce_challenge.as_str().to_string())
            .same_site(SameSite::Strict)
            .secure(true)
            .http_only(true)
            .path("/")
            .build(),
    );
    let cookies = cookies.add(
        CookieBuilder::new("pkce_verifier", pkce_verifier.secret().clone())
            .same_site(SameSite::Lax)
            .secure(true)
            .http_only(true)
            .path("/")
            .build(),
    );

    let mut request = config
        .inner
        .client
        .authorize_url(CsrfToken::new_random)
        .set_pkce_challenge(pkce_challenge);
    for r in &config.inner.scopes {
        request = request.add_scope(Scope::new(r.to_string()));
    }
    let (url, csrf_token) = request.url();

    let cookies = cookies.add(
        CookieBuilder::new("oauth_state", csrf_token.secret().clone())
            .same_site(SameSite::Lax)
            .secure(true)
            .http_only(true)
            .path("/")
            .build(),
    );

    (cookies, Redirect::to(url.as_str()))
}

#[derive(Deserialize)]
pub struct RedirectParameters {
    code: String,
    state: String,
}

pub async fn redirect(
    mut cookies: PrivateCookieJar,
    State(config): State<DiscordAuthConfig>,
    Query(RedirectParameters { code, state }): Query<RedirectParameters>,
) -> Result<(PrivateCookieJar, Redirect), WebError> {
    let code = AuthorizationCode::new(code);

    let saved_state = cookies.get("oauth_state").ok_or(WebError::BadRequest)?;
    if state != saved_state.value() {
        return Err(WebError::BadRequest);
    }
    cookies = cookies.remove(saved_state);

    if let Some(pkce_challenge) = cookies.get("pkce_challenge") {
        cookies = cookies.remove(pkce_challenge);
    }
    let pkce_verifier = if let Some(pkce_verifier) = cookies.get("pkce_verifier") {
        let secret = pkce_verifier.value().to_string();
        cookies = cookies.remove(pkce_verifier);
        secret
    } else {
        return Err(WebError::BadRequest);
    };
    let redirect_to = if let Some(login_next) = cookies.get(LOGIN_NEXT_COOKIE) {
        let redirect_to = safe_login_next(Some(login_next.value())).unwrap_or_else(|| "/".into());
        cookies = cookies.remove(login_next_cookie(String::new()));
        redirect_to
    } else {
        "/".to_string()
    };
    let mut request = config.inner.client.exchange_code(code);
    request = request.set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier));
    let response = request.request_async(&config.inner.http_client).await?;
    let token = response.access_token().secret().clone();
    let token_hash = ultros_db::auth_revocation::hash_auth_token(&token);
    let issued_at_ms = chrono::Utc::now().timestamp_millis();
    // store the token into a cookie
    let mut cookie = discord_auth_cookie(token);
    let mut iat_cookie = discord_auth_iat_cookie(issued_at_ms, &token_hash);
    if let Some(expires_in) = response.expires_in() {
        let max_age = Duration::seconds(expires_in.as_secs().min(i64::MAX as u64) as i64);
        cookie.set_max_age(max_age);
        iat_cookie.set_max_age(max_age);
    }
    cookies = cookies.add(cookie).add(iat_cookie);
    Ok((cookies, Redirect::to(&redirect_to)))
}

#[allow(clippy::collapsible_if)]
pub async fn logout(
    cookie_jar: PrivateCookieJar,
    State(config): State<DiscordAuthConfig>,
    State(cache): State<AuthUserCache>,
    State(db): State<UltrosDb>,
    State(senders): State<crate::event::EventSenders>,
) -> Result<(PrivateCookieJar, Redirect), WebError> {
    let cookie = cookie_jar
        .get("discord_auth")
        .ok_or(WebError::NotAuthenticated)?;

    let token_value = cookie.value().to_string();
    let token_hash = ultros_db::auth_revocation::hash_auth_token(&token_value);
    let durable_result = db
        .revoke_auth_token(
            &token_hash,
            ultros_db::auth_revocation::DEFAULT_AUTH_TOKEN_REVOCATION_TTL_SECS,
        )
        .await;
    let _ = senders
        .auth_revocations
        .send(crate::event::AuthRevocationSignal::TokenHash(token_hash));
    invalidate_session_on_logout(&cache, &token_value, async {
        revoke_discord_token_best_effort(&config, token_value.clone()).await;
    })
    .await;
    // Require the durable Postgres revocation record to commit before reporting
    // logout success, so a DB outage cannot silently leave remote replicas
    // accepting the session.
    durable_result?;

    let cookie_jar = cookie_jar
        .remove(super::plugin::browser::clear_link_cookie())
        .remove(login_next_cookie(String::new()))
        .remove(discord_auth_removal_cookie())
        .remove(discord_auth_iat_removal_cookie());
    Ok((cookie_jar, Redirect::to("/")))
}

pub(crate) async fn revoke_discord_token_best_effort(
    config: &DiscordAuthConfig,
    token_value: String,
) {
    #[cfg(feature = "test-auth")]
    if test_auth::is_fixture(&token_value) {
        return;
    }
    let token = AccessToken::new(token_value);
    if let Ok(revocable_token) = config
        .inner
        .client
        .revoke_token(StandardRevocableToken::AccessToken(token))
        && let Err(e) = revocable_token
            .request_async(&config.inner.http_client)
            .await
    {
        tracing::warn!("Failed to revoke discord token: {}", e);
    }
}

async fn invalidate_session_on_logout(
    cache: &AuthUserCache,
    token: &str,
    revoke: impl std::future::Future<Output = ()>,
) {
    cache.remove_token(token).await;
    revoke.await;
    // A validation may have started after the first invalidation but before
    // Discord processed the revocation. Evict its result and invalidate its
    // generation too, including when revocation failed or timed out.
    cache.remove_token(token).await;
}

/// Positive Discord results are valid for at most 60 seconds. Reads
/// never extend this deadline, so active sessions revalidate frequently and
/// worst-case staleness stays tightly bounded even if a cross-replica wake-up
/// is delayed.
const AUTH_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
const AUTH_CACHE_CAPACITY: usize = 10_000;

#[derive(Clone)]
pub struct AuthUserCache {
    users: Arc<RwLock<HashMap<[u8; 32], CachedAuthUser>>>,
    invalidation: Arc<AtomicU64>,
}

struct CachedAuthUser {
    user: AuthDiscordUser,
    expires_at: Instant,
}

// Cache keys are hashes of bearer credentials; never include them in diagnostic output.
impl fmt::Debug for AuthUserCache {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthUserCache").finish_non_exhaustive()
    }
}

impl AuthUserCache {
    pub fn new() -> Self {
        Self {
            users: Arc::default(),
            invalidation: Arc::default(),
        }
    }

    #[cfg(any(test, feature = "test-auth"))]
    pub(crate) async fn store_user(&self, token: &str, user: AuthDiscordUser) {
        self.store_user_with_capacity(
            token,
            user,
            AUTH_CACHE_CAPACITY,
            self.invalidation.load(Ordering::Relaxed),
        )
        .await;
    }

    async fn store_user_with_capacity(
        &self,
        token: &str,
        user: AuthDiscordUser,
        capacity: usize,
        validation_generation: u64,
    ) {
        let token_hash = ultros_db::auth_revocation::hash_auth_token(token);
        let mut users = self.users.write().await;
        // A validation that started before logout/account deletion must not
        // repopulate the cache after invalidation. An unrelated logout may
        // cause one extra validation, but keeps coordination state bounded.
        if self.invalidation.load(Ordering::Relaxed) != validation_generation {
            return;
        }
        let now = Instant::now();
        users.retain(|_, entry| entry.expires_at > now);
        if capacity == 0 {
            return;
        }
        if users.len() >= capacity && !users.contains_key(&token_hash) {
            let oldest = users
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(hash, _)| *hash);
            if let Some(oldest) = oldest {
                users.remove(&oldest);
            }
        }
        let ttl = AUTH_CACHE_TTL;
        #[cfg(feature = "test-auth")]
        let ttl = if test_auth::is_fixture(token) {
            test_auth::FIXTURE_TTL
        } else {
            ttl
        };
        users.insert(
            token_hash,
            CachedAuthUser {
                user,
                expires_at: now + ttl,
            },
        );
    }

    pub(crate) async fn get_user(&self, token: &str) -> Option<AuthDiscordUser> {
        let token_hash = ultros_db::auth_revocation::hash_auth_token(token);
        let users = self.users.read().await;
        users
            .get(&token_hash)
            .filter(|entry| entry.expires_at > Instant::now())
            .map(|entry| entry.user.clone())
    }

    pub(crate) async fn remove_token(&self, token: &str) {
        let token_hash = ultros_db::auth_revocation::hash_auth_token(token);
        self.remove_token_hash(&token_hash).await;
    }

    pub(crate) async fn remove_token_hash(&self, token_hash: &[u8; 32]) {
        let mut users = self.users.write().await;
        users.remove(token_hash);
        self.invalidation.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) async fn remove_user(&self, user_id: u64) {
        let mut users = self.users.write().await;
        users.retain(|_, entry| entry.user.id != user_id);
        self.invalidation.fetch_add(1, Ordering::Relaxed);
    }

    /// Flush every cached session and advance the invalidation generation so
    /// in-flight Discord validations cannot repopulate entries that may have
    /// been revoked while the cross-replica `PgListener` was disconnected.
    pub(crate) async fn clear(&self) {
        let mut users = self.users.write().await;
        users.clear();
        self.invalidation.fetch_add(1, Ordering::Relaxed);
    }
}

fn invalid_discord_credentials(error: &serenity::Error) -> bool {
    matches!(error, serenity::Error::Http(error)
        if error.status_code().is_some_and(|status| matches!(status.as_u16(), 401 | 403)))
}

#[derive(Debug, Clone)]
pub struct AuthDiscordUser {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) avatar_url: String,
}

impl AuthDiscordUser {
    /// This user as the author of a list edit.
    pub(crate) fn actor(&self, origin: Origin) -> Actor {
        Actor {
            user_id: self.id as i64,
            username: self.name.clone(),
            origin,
        }
    }
}

impl<S> FromRequestParts<S> for AuthDiscordUser
where
    S: Send + Sync,
    axum_extra::extract::cookie::Key: FromRef<S>,
    UltrosDb: FromRef<S>,
    AuthUserCache: FromRef<S>,
{
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let cookie_jar: PrivateCookieJar<Key> = PrivateCookieJar::from_request_parts(parts, state)
            .await
            .unwrap();
        let discord_auth = cookie_jar
            .get("discord_auth")
            .ok_or(ApiError::NoAuthCookie)?;
        // get the discord user
        let State(ultros): State<UltrosDb> = State::from_request_parts(parts, state).await.unwrap();
        let State(user_cache): State<AuthUserCache> =
            State::from_request_parts(parts, state).await.unwrap();

        let validation_generation = user_cache.invalidation.load(Ordering::Relaxed);
        if let Some(user) = user_cache.get_user(discord_auth.value()).await {
            return Ok(user);
        }

        // A synthetic login is valid only while its explicit cache entry
        // exists. Never send a missing or expired fixture to Discord.
        #[cfg(feature = "test-auth")]
        if test_auth::is_fixture(discord_auth.value()) {
            return Err(ApiError::DiscordTokenInvalid(Box::new(cookie_jar)));
        }

        let token_hash = ultros_db::auth_revocation::hash_auth_token(discord_auth.value());
        if ultros.is_auth_token_revoked(&token_hash).await? {
            user_cache.remove_token_hash(&token_hash).await;
            return Err(ApiError::DiscordTokenInvalid(Box::new(cookie_jar)));
        }

        let http = Http::new(&format!("Bearer {}", discord_auth.value()));
        let user =
            match tokio::time::timeout(std::time::Duration::from_secs(10), http.get_current_user())
                .await
            {
                Ok(Ok(user)) => user,
                Ok(Err(error)) if invalid_discord_credentials(&error) => {
                    user_cache.remove_token_hash(&token_hash).await;
                    return Err(ApiError::DiscordTokenInvalid(Box::new(cookie_jar)));
                }
                // Fail closed, but preserve the browser's cookie on a Discord
                // outage or rate limit so retrying doesn't require another login.
                Ok(Err(error)) => return Err(anyhow::anyhow!(error).into()),
                Err(_) => return Err(anyhow::anyhow!("Discord authentication timed out").into()),
            };
        let issued_at = cookie_issued_at(&cookie_jar, &token_hash);
        let avatar_url = user
            .static_avatar_url()
            .unwrap_or_else(|| user.default_avatar_url());
        let user = AuthDiscordUser {
            id: user.id.get(),
            name: user.name.clone(),
            avatar_url,
        };
        if !ultros
            .verify_session_and_upsert_discord_user(
                &token_hash,
                user.id,
                user.name.clone(),
                issued_at,
            )
            .await?
        {
            user_cache.remove_token_hash(&token_hash).await;
            return Err(ApiError::DiscordTokenInvalid(Box::new(cookie_jar)));
        }
        user_cache
            .store_user_with_capacity(
                discord_auth.value(),
                user.clone(),
                AUTH_CACHE_CAPACITY,
                validation_generation,
            )
            .await;
        Ok(user)
    }
}

#[derive(Clone)]
pub struct DiscordAuthConfig {
    inner: Arc<DiscordAuthConfigImpl>,
}

/// Concrete typestate for the Discord OAuth client: auth URI, token URI and
/// revocation URL are all configured; the device-auth and introspection URLs
/// are unused. The redirect URI is set on the client but isn't tracked by the
/// typestate generics.
type DiscordOAuthClient = BasicClient<
    EndpointSet,    // HasAuthUrl
    EndpointNotSet, // HasDeviceAuthUrl
    EndpointNotSet, // HasIntrospectionUrl
    EndpointSet,    // HasRevocationUrl
    EndpointSet,    // HasTokenUrl
>;

/// Provides authentication params
struct DiscordAuthConfigImpl {
    pub scopes: HashSet<OAuthScope>,
    pub client: DiscordOAuthClient,
    /// Shared async HTTP client for OAuth token exchange / revocation. v5
    /// requires us to bring our own `AsyncHttpClient` and configure it not to
    /// follow redirects to avoid SSRF on the token endpoint. We use the
    /// `reqwest` that oauth2 re-exports so the `AsyncHttpClient` trait impl is
    /// guaranteed to match — it is the same 0.12 `reqwest` ultros depends on.
    pub http_client: oauth2::reqwest::Client,
}

impl DiscordAuthConfig {
    pub fn new(
        client_id: String,
        client_secret: String,
        redirect_url: String,
        scopes: HashSet<OAuthScope>,
    ) -> Self {
        let client = BasicClient::new(ClientId::new(client_id))
            .set_client_secret(ClientSecret::new(client_secret))
            .set_auth_uri(
                AuthUrl::new("https://discord.com/api/oauth2/authorize".to_string())
                    .expect("Failed to parse url"),
            )
            .set_token_uri(
                TokenUrl::new("https://discord.com/api/oauth2/token".to_string())
                    .expect("Failed to parse token url"),
            )
            .set_redirect_uri(
                RedirectUrl::new(redirect_url.clone())
                    .unwrap_or_else(|_| panic!("Failed to parse redirect URL {}", redirect_url)),
            )
            .set_revocation_url(
                RevocationUrl::new("https://discord.com/api/oauth2/token/revoke".to_string())
                    .expect("Failed to parse revoke URL"),
            );
        let http_client = oauth2::reqwest::ClientBuilder::new()
            .timeout(std::time::Duration::from_secs(10))
            .redirect(oauth2::reqwest::redirect::Policy::none())
            .build()
            .expect("Failed to build oauth2 reqwest client");
        Self {
            inner: Arc::new(DiscordAuthConfigImpl {
                scopes,
                client,
                http_client,
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Test-only login bypass.
//
// Compile-time gated so the route can't accidentally ship to production:
// prod Docker builds don't pass `--features test-auth`, so this code isn't
// even in the binary. Local E2E + CI E2E builds opt in explicitly.
//
// Flow: caller hits `GET /test/login?user_id=...&username=...`, we
//   1. upsert the `discord_user` row,
//   2. seed an `AuthDiscordUser` into the in-memory `AuthUserCache` keyed by
//      a sentinel token like `test-token-<user_id>`,
//   3. set the `discord_auth` cookie to that token,
// so subsequent requests resolve via the cache and never touch Discord.
#[cfg(feature = "test-auth")]
pub mod test_auth {
    use super::{AuthDiscordUser, AuthUserCache};
    use axum::{
        extract::{Query, State},
        response::Redirect,
    };
    use axum_extra::extract::PrivateCookieJar;
    use serde::Deserialize;
    use ultros_db::UltrosDb;

    use crate::web::error::WebError;

    // Multi-tab adoption and reconnect scenarios can take several minutes
    // on a debug build. Fixture sessions have no upstream token to refresh.
    pub(super) const FIXTURE_TTL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
    const TOKEN_PREFIX: &str = "test-token-";

    pub(super) fn is_fixture(token: &str) -> bool {
        token
            .strip_prefix(TOKEN_PREFIX)
            .is_some_and(|id| id.parse::<u64>().is_ok())
    }

    #[derive(Deserialize)]
    pub struct TestLoginParams {
        pub user_id: u64,
        #[serde(default = "default_username")]
        pub username: String,
        #[serde(default = "default_redirect")]
        pub redirect: String,
    }

    fn default_username() -> String {
        "TestUser".to_string()
    }

    fn default_redirect() -> String {
        "/".to_string()
    }

    pub async fn test_login(
        cookies: PrivateCookieJar,
        State(db): State<UltrosDb>,
        State(cache): State<AuthUserCache>,
        Query(params): Query<TestLoginParams>,
    ) -> Result<(PrivateCookieJar, Redirect), WebError> {
        db.get_or_create_discord_user(params.user_id, params.username.clone())
            .await?;

        let token = format!("{TOKEN_PREFIX}{}", params.user_id);
        let token_hash = ultros_db::auth_revocation::hash_auth_token(&token);
        db.clear_auth_token_revocation(&token_hash).await?;
        let user = AuthDiscordUser {
            id: params.user_id,
            name: params.username,
            avatar_url: format!(
                "https://cdn.discordapp.com/embed/avatars/{}.png",
                params.user_id % 5
            ),
        };
        cache.store_user(&token, user).await;

        // Same builder as `oauth::redirect`. It drops `Secure` under this
        // feature so local E2E works over plain http — see
        // `DISCORD_AUTH_SECURE` — and the removal follows it there.
        let cookie = super::discord_auth_cookie(token);
        let iat_cookie =
            super::discord_auth_iat_cookie(chrono::Utc::now().timestamp_millis(), &token_hash);

        let redirect = if params.redirect.starts_with('/') {
            params.redirect.as_str()
        } else {
            "/"
        };
        Ok((cookies.add(cookie).add(iat_cookie), Redirect::to(redirect)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached_user(id: u64) -> AuthDiscordUser {
        AuthDiscordUser {
            id,
            name: format!("user-{id}"),
            avatar_url: String::new(),
        }
    }

    #[cfg(feature = "test-auth")]
    #[tokio::test(start_paused = true)]
    async fn synthetic_sessions_outlast_a_slow_list_test_but_still_expire_or_revoke() {
        let cache = AuthUserCache::new();
        cache.store_user("test-token-1", cached_user(1)).await;
        cache.store_user("test-token-2", cached_user(2)).await;
        cache
            .store_user("test-token-unrelated", cached_user(3))
            .await;
        tokio::time::advance(AUTH_CACHE_TTL).await;
        assert!(cache.get_user("test-token-unrelated").await.is_none());
        assert_eq!(cache.get_user("test-token-1").await.unwrap().id, 1);
        cache.remove_user(1).await;
        assert!(cache.get_user("test-token-1").await.is_none());
        tokio::time::advance(test_auth::FIXTURE_TTL - AUTH_CACHE_TTL).await;
        assert!(cache.get_user("test-token-2").await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn active_sessions_expire_without_sliding_the_deadline() {
        let cache = AuthUserCache::new();
        cache.store_user("token", cached_user(1)).await;
        tokio::time::advance(AUTH_CACHE_TTL / 2).await;
        assert_eq!(cache.get_user("token").await.unwrap().id, 1);
        tokio::time::advance(AUTH_CACHE_TTL / 2).await;
        assert!(cache.get_user("token").await.is_none());
        // A newly validated result is usable again, with fresh profile data.
        cache.store_user("token", cached_user(2)).await;
        assert_eq!(cache.get_user("token").await.unwrap().id, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn cache_is_bounded_and_reclaims_expired_entries() {
        let cache = AuthUserCache::new();
        cache
            .store_user_with_capacity("old", cached_user(1), 2, 0)
            .await;
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        cache
            .store_user_with_capacity("new", cached_user(2), 2, 0)
            .await;
        cache
            .store_user_with_capacity("third", cached_user(3), 2, 0)
            .await;
        assert!(cache.get_user("old").await.is_none());
        assert_eq!(cache.users.read().await.len(), 2);
        cache
            .store_user_with_capacity("new", cached_user(4), 2, 0)
            .await;
        assert!(cache.get_user("third").await.is_some());
        tokio::time::advance(AUTH_CACHE_TTL).await;
        cache
            .store_user_with_capacity("last", cached_user(5), 2, 0)
            .await;
        assert_eq!(cache.users.read().await.len(), 1);
    }

    #[tokio::test]
    async fn logout_removes_one_token_and_account_deletion_removes_all_sessions() {
        let cache = AuthUserCache::new();
        cache.store_user("first", cached_user(1)).await;
        cache.store_user("second", cached_user(1)).await;
        cache.store_user("other-user", cached_user(2)).await;
        cache.remove_token("first").await;
        assert!(cache.get_user("first").await.is_none());
        assert!(cache.get_user("second").await.is_some());
        cache.remove_user(1).await;
        assert!(cache.get_user("second").await.is_none());
        assert!(cache.get_user("other-user").await.is_some());
        assert!(!format!("{cache:?}").contains("other-user"));
    }

    #[tokio::test]
    async fn validation_started_before_logout_cannot_repopulate_cache() {
        let cache = AuthUserCache::new();
        let generation = cache.invalidation.load(Ordering::Relaxed);
        cache.remove_token("token").await;
        cache
            .store_user_with_capacity("token", cached_user(1), 2, generation)
            .await;
        assert!(cache.get_user("token").await.is_none());
    }

    #[tokio::test]
    async fn logout_invalidates_validations_started_during_revocation() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let request_entered = entered.clone();
        let release_request = release.clone();
        let cache = AuthUserCache::new();
        cache.store_user("token", cached_user(1)).await;
        let logout_cache = cache.clone();
        // OAuth2 deliberately refuses HTTP revocation endpoints. Inject the
        // awaited operation instead of relying on an insecure local mock URL.
        let logout = tokio::spawn(async move {
            invalidate_session_on_logout(&logout_cache, "token", async move {
                request_entered.notify_one();
                release_request.acquire().await.unwrap().forget();
            })
            .await;
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        // This validation started after logout's first invalidation while
        // Discord could still consider the token valid.
        let generation = cache.invalidation.load(Ordering::Relaxed);
        cache
            .store_user_with_capacity("token", cached_user(1), 2, generation)
            .await;
        assert!(cache.get_user("token").await.is_some());
        release.add_permits(1);
        tokio::time::timeout(std::time::Duration::from_secs(2), logout)
            .await
            .unwrap()
            .unwrap();
        assert!(
            cache.get_user("token").await.is_none(),
            "logout must evict validation completed during revocation"
        );
        cache
            .store_user_with_capacity("token", cached_user(1), 2, generation)
            .await;
        assert!(
            cache.get_user("token").await.is_none(),
            "a late completion from that generation must also be rejected"
        );
    }

    #[tokio::test]
    async fn discord_outages_and_rate_limits_do_not_invalidate_credentials() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        for status in [401, 403, 429, 500] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let app = axum::Router::new().fallback(move || async move {
                (
                    axum::http::StatusCode::from_u16(status).unwrap(),
                    axum::Json(serde_json::json!({"code": 0, "message": "test response"})),
                )
            });
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let http = serenity::HttpBuilder::new("Bearer test-token")
                .proxy(format!("http://{address}"))
                .ratelimiter_disabled(true)
                .build();
            let result =
                tokio::time::timeout(std::time::Duration::from_secs(5), http.get_current_user())
                    .await;
            server.abort();
            let error = result.unwrap().unwrap_err();
            assert_eq!(
                invalid_discord_credentials(&error),
                matches!(status, 401 | 403),
                "status {status}"
            );
        }
    }

    /// Every attribute the browser matches a removal on must be repeated from
    /// the write, or the removal is filed against a different stored cookie
    /// and the real one survives. This is the invariant that keeps `logout`,
    /// `delete_user` and `ApiError::DiscordTokenInvalid` able to log a user
    /// out at all from a nested route.
    #[test]
    fn discord_auth_removal_matches_the_writes_attributes() {
        let write = discord_auth_cookie("a-token".to_string());
        let removal = discord_auth_removal_cookie();

        assert_eq!(removal.name(), write.name());
        assert_eq!(
            removal.path(),
            write.path(),
            "Path is part of the match key"
        );
        assert_eq!(
            removal.domain(),
            write.domain(),
            "Domain is part of the match key"
        );
        assert_eq!(removal.secure(), write.secure());
        assert_eq!(removal.http_only(), write.http_only());
        assert_eq!(removal.same_site(), write.same_site());
    }

    /// ...and it has to actually expire. Matching attributes alone would just
    /// overwrite the token with an empty value the browser keeps forever.
    #[test]
    fn discord_auth_removal_expires_in_the_past() {
        let removal = discord_auth_removal_cookie();

        assert_eq!(removal.value(), "");
        assert_eq!(removal.max_age(), Some(Duration::seconds(0)));
        let expires = removal
            .expires_datetime()
            .expect("a removal must carry an expiry");
        assert!(
            expires < cookie::time::OffsetDateTime::now_utc(),
            "expiry must be in the past, got {expires}"
        );
    }

    /// The end-to-end shape, through the jar the handlers actually use: what
    /// reaches the browser as `Set-Cookie` must still carry `Path=/`.
    ///
    /// `CookieJar::remove` calls `make_removal` on the cookie it is handed and
    /// keeps only the attributes already on it, so passing a bare
    /// `Cookie::from("discord_auth")` — what all three removal sites did
    /// before — produced `Path: None` here.
    #[test]
    fn discord_auth_removal_reaches_the_browser_with_the_path() {
        let mut jar = cookie::CookieJar::new();
        jar.add_original(discord_auth_cookie("a-token".to_string()));
        jar.remove(discord_auth_removal_cookie());

        let removal = jar.delta().next().expect("a removal must be emitted");
        assert_eq!(removal.path(), Some("/"));
        assert_eq!(removal.value(), "");
    }

    #[tokio::test]
    async fn clear_evicts_all_sessions_and_blocks_in_flight_validations() {
        let cache = AuthUserCache::new();
        cache.store_user("first", cached_user(1)).await;
        cache.store_user("second", cached_user(2)).await;
        let generation = cache.invalidation.load(Ordering::Relaxed);

        cache.clear().await;
        assert!(cache.get_user("first").await.is_none());
        assert!(cache.get_user("second").await.is_none());

        cache
            .store_user_with_capacity("first", cached_user(1), 4, generation)
            .await;
        assert!(
            cache.get_user("first").await.is_none(),
            "in-flight validations started before PgListener reconnect flush must not repopulate"
        );
    }

    #[tokio::test]
    async fn remove_token_hash_evicts_matching_session_without_raw_token() {
        let cache = AuthUserCache::new();
        cache.store_user("secret-1", cached_user(1)).await;
        cache.store_user("secret-2", cached_user(2)).await;
        let hash = ultros_db::auth_revocation::hash_auth_token("secret-1");
        cache.remove_token_hash(&hash).await;
        assert!(cache.get_user("secret-1").await.is_none());
        assert!(cache.get_user("secret-2").await.is_some());
    }

    #[test]
    fn discord_auth_iat_removal_matches_the_writes_attributes() {
        let token_hash = ultros_db::auth_revocation::hash_auth_token("a-token");
        let write = discord_auth_iat_cookie(1_700_000_000_000, &token_hash);
        let removal = discord_auth_iat_removal_cookie();

        assert_eq!(removal.name(), write.name());
        assert_eq!(removal.path(), write.path());
        assert_eq!(removal.domain(), write.domain());
        assert_eq!(removal.secure(), write.secure());
        assert_eq!(removal.http_only(), write.http_only());
        assert_eq!(removal.same_site(), write.same_site());
        assert_eq!(removal.value(), "");
        assert_eq!(removal.max_age(), Some(Duration::seconds(0)));
    }

    #[test]
    fn cookie_issued_at_rejects_timestamp_bound_to_different_token() {
        let key = Key::generate();
        let token_a_hash = ultros_db::auth_revocation::hash_auth_token("token-a");
        let token_b_hash = ultros_db::auth_revocation::hash_auth_token("token-b");
        let issued_ms = 1_750_000_000_123_i64;
        let jar = PrivateCookieJar::new(key).add(discord_auth_iat_cookie(issued_ms, &token_b_hash));

        assert_eq!(
            cookie_issued_at(&jar, &token_b_hash).timestamp_millis(),
            issued_ms
        );
        assert_eq!(
            cookie_issued_at(&jar, &token_a_hash).timestamp_millis(),
            0,
            "an iat cookie issued for token-b must not validate token-a"
        );
    }

    #[test]
    fn a_new_login_replaces_or_clears_an_abandoned_destination() {
        use axum::{
            http::{HeaderMap, header},
            response::IntoResponse,
        };

        let key = Key::generate();
        let first = set_login_next(PrivateCookieJar::new(key.clone()), Some("/plugin/verify"))
            .into_response();
        // Send only the encrypted name/value back, just as a browser would.
        let pair = first.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, pair.parse().unwrap());
        let incoming = || PrivateCookieJar::from_headers(&headers, key.clone());
        assert_eq!(
            incoming().get(LOGIN_NEXT_COOKIE).unwrap().value(),
            "/plugin/verify"
        );
        for next in [None, Some("//invalid.example")] {
            let cleared = set_login_next(incoming(), next);
            assert!(cleared.get(LOGIN_NEXT_COOKIE).is_none());
            let response = cleared.into_response();
            let removal =
                Cookie::parse(response.headers()[header::SET_COOKIE].to_str().unwrap()).unwrap();
            assert_eq!(removal.name(), LOGIN_NEXT_COOKIE);
            assert_eq!(removal.path(), Some("/"));
            assert_eq!(removal.max_age(), Some(Duration::ZERO));
        }
        let replaced = set_login_next(incoming(), Some("/profile"));
        assert_eq!(replaced.get(LOGIN_NEXT_COOKIE).unwrap().value(), "/profile");
    }

    #[test]
    fn only_a_verification_login_continues_pending_pairing() {
        let jar = || PrivateCookieJar::new(Key::generate()).add(("ultros_game_link", "pending"));
        for next in [None, Some("/profile"), Some("/plugin/devices")] {
            assert!(
                set_login_next(jar(), next)
                    .get("ultros_game_link")
                    .is_none()
            );
        }
        let verify = set_login_next(jar(), Some("/plugin/verify"));
        assert!(verify.get("ultros_game_link").is_some());
    }

    #[test]
    fn safe_login_next_accepts_same_origin_relative_paths() {
        assert_eq!(
            safe_login_next(Some("/list/invite/abc123")),
            Some("/list/invite/abc123".to_string())
        );
        assert_eq!(
            safe_login_next(Some("  /settings?tab=account  ")),
            Some("/settings?tab=account".to_string())
        );
    }

    #[test]
    fn safe_login_next_rejects_external_or_malformed_targets() {
        assert_eq!(safe_login_next(None), None);
        assert_eq!(safe_login_next(Some("")), None);
        assert_eq!(safe_login_next(Some("https://evil.example")), None);
        assert_eq!(safe_login_next(Some("//evil.example/path")), None);
        assert_eq!(safe_login_next(Some("/\\evil")), None);
        assert_eq!(
            safe_login_next(Some("/path\r\nLocation: //evil.example")),
            None
        );
        assert_eq!(safe_login_next(Some("/\t/evil.example")), None);
        assert_eq!(safe_login_next(Some("/ /evil.example")), None);
    }
}
