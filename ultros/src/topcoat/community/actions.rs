//! HTML form adapters. Use the authenticated handlers so permissions, Discord
//! checks, invitation limits, list activity and live broadcasts have one owner.
use super::*;
use crate::web::{self, error::ApiError, oauth::AuthDiscordUser};
use axum::{
    Form, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use ultros_api_types::list::{CreateInvite, ShareListGroup, ShareListRole, ShareListUser};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    action: String,
    viewer: u64,
    id: Option<i32>,
    person: Option<i64>,
    group: Option<i32>,
    role: Option<i32>,
    name: Option<String>,
    token: Option<String>,
    limit: Option<String>,
    permission: Option<String>,
    confirm: Option<String>,
}

fn invalid() -> ApiError {
    ApiError::BadRequest("Invalid sharing form")
}

impl Change {
    fn limit(&self) -> Result<Option<i32>, ApiError> {
        match self.limit.as_deref() {
            Some("") => Ok(None),
            Some(n) => n
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .map(Some)
                .ok_or_else(invalid),
            None => Err(invalid()),
        }
    }
    fn permission(&self) -> Result<ListPermission, ApiError> {
        match self.permission.as_deref() {
            Some("read") => Ok(ListPermission::Read),
            Some("write") => Ok(ListPermission::Write),
            _ => Err(invalid()),
        }
    }
    fn token(&self) -> Result<String, ApiError> {
        self.token
            .clone()
            .filter(|token| valid_token(token))
            .ok_or_else(invalid)
    }
    fn name(&self) -> Result<String, ApiError> {
        let name = self.name.as_deref().unwrap_or_default().trim();
        if name.is_empty() || name.chars().count() > 100 || name.contains(char::is_control) {
            return Err(invalid());
        }
        Ok(name.to_owned())
    }

    fn failure(&self) -> String {
        match self.action.as_str() {
            "accept-group" | "accept-list" => format!(
                "/{}/invite/{}?status=invalid",
                if self.action == "accept-list" {
                    "list"
                } else {
                    "group"
                },
                self.token().unwrap_or_default()
            ),
            _ if self.is_list() => self
                .id
                .map(|id| format!("/list/{id}?share=1&status=failed"))
                .unwrap_or_else(|| "/list".into()),
            _ => self
                .id
                .map(|id| format!("/groups/{id}?status=failed"))
                .unwrap_or_else(|| "/groups?status=failed".into()),
        }
    }

    fn is_list(&self) -> bool {
        self.action.ends_with("-list")
            || self.action.starts_with("share-")
            || self.action.starts_with("unshare-")
    }

    async fn apply(&self, state: WebState, user: AuthDiscordUser) -> Result<String, ApiError> {
        let db = State(state.db);
        let bot = State(state.bot_admin);
        let events = State(state.event_senders);
        let person = || self.person.filter(|n| *n > 0).ok_or_else(invalid);
        let role = || self.role.filter(|n| *n > 0).ok_or_else(invalid);
        let group = || self.group.filter(|n| *n > 0).ok_or_else(invalid);
        let action = self.action.as_str();
        match action {
            "create" | "link" => {
                let Json(created) = if action == "link" {
                    web::create_group_from_guild(
                        db,
                        bot,
                        user,
                        Json(CreateGroupFromGuild {
                            guild_id: person()?,
                        }),
                    )
                    .await?
                } else {
                    web::create_group(db, user, Json(CreateGroup { name: self.name()? })).await?
                };
                return Ok(format!("/groups/{}?status=created", created.id));
            }
            "accept-group" => {
                let Json(joined) = web::use_group_invite(db, user, Path(self.token()?)).await?;
                return Ok(format!("/groups/{joined}?status=joined"));
            }
            "accept-list" => {
                let Json(joined) = web::use_invite(db, events, user, Path(self.token()?)).await?;
                return Ok(format!("/list/{joined}"));
            }
            _ => {}
        }
        let id = self.id.filter(|n| *n > 0).ok_or_else(invalid)?;
        let access = format!("/list/{id}?share=1&status=access");
        let members = format!("/groups/{id}?status=member");
        let roles = format!("/groups/{id}?tab=roles&status=role");
        let sync = format!("/groups/{id}?tab=roles&status=sync");
        let result = match action {
            "delete" if self.confirm.as_deref() == Some("DELETE") => {
                let _ = web::delete_group(db, user, Path(id)).await?;
                "/groups?status=removed".into()
            }
            "leave" => {
                let me = user.id as i64;
                let _ = web::remove_group_member(db, user, Path((id, me))).await?;
                "/groups?status=released".into()
            }
            "add" => {
                let body = Some(Json(Some(AddGroupMember {
                    display_name: self.name.clone(),
                })));
                if self.role.is_some() {
                    let role = role()?;
                    let _ = web::add_group_role_member(db, user, Path((id, role, person()?)), body)
                        .await?;
                    format!("{members}&role={role}")
                } else {
                    let _ = web::add_group_member(db, user, Path((id, person()?)), body).await?;
                    members
                }
            }
            "remove" => {
                let _ = web::remove_group_member(db, user, Path((id, person()?))).await?;
                members
            }
            "detach" => {
                let role = role()?;
                let _ =
                    web::remove_group_role_member(db, user, Path((id, role, person()?))).await?;
                format!("{members}&role={role}")
            }
            "create-role" => {
                let _ = web::create_group_role(
                    db,
                    user,
                    Path(id),
                    Json(CreateGroupRole { name: self.name()? }),
                )
                .await?;
                roles
            }
            "rename-role" => {
                let _ = web::rename_group_role(
                    db,
                    user,
                    Path((id, role()?)),
                    Json(RenameGroupRole { name: self.name()? }),
                )
                .await?;
                roles
            }
            "delete-role" => {
                let _ = web::delete_group_role(db, user, Path((id, role()?))).await?;
                roles
            }
            "import-role" => {
                let _ = web::import_group_discord_role(
                    db,
                    bot,
                    user,
                    Path(id),
                    Json(ImportDiscordRole {
                        discord_role_id: person()?,
                    }),
                )
                .await?;
                sync
            }
            "sync" => {
                let Json(response) = web::sync_group(db, bot, user, Path(id)).await?;
                match response.status {
                    GroupSyncStatus::Ran => sync,
                    GroupSyncStatus::RecentlySynced => {
                        format!("/groups/{id}?tab=roles&status=recent")
                    }
                }
            }
            "invite-group" => {
                let _ = web::create_group_invite(
                    db,
                    user,
                    Path(id),
                    Json(CreateGroupInvite {
                        max_uses: self.limit()?,
                    }),
                )
                .await?;
                format!("/groups/{id}?tab=invites&status=invite")
            }
            "revoke-group" => {
                let _ = web::delete_group_invite(db, user, Path(self.token()?)).await?;
                format!("/groups/{id}?tab=invites&status=revoked")
            }
            "invite-list" => {
                let _ = web::create_invite(
                    db,
                    events,
                    user,
                    Path(id),
                    Json(CreateInvite {
                        permission: self.permission()?,
                        max_uses: self.limit()?,
                    }),
                )
                .await?;
                format!("/list/{id}?share=1&status=invite#tc-invitations")
            }
            "revoke-list" => {
                let _ = web::delete_invite(db, user, Path(self.token()?)).await?;
                format!("/list/{id}?share=1&status=revoked#tc-invitations")
            }
            "share-user" => {
                let _ = web::share_list_with_user(
                    db,
                    events,
                    user,
                    Path(id),
                    Json(ShareListUser {
                        user_id: person()?,
                        permission: self.permission()?,
                    }),
                )
                .await?;
                access
            }
            "share-group" => {
                let _ = web::share_list_with_group(
                    db,
                    events,
                    user,
                    Path(id),
                    Json(ShareListGroup {
                        group_id: group()?,
                        permission: self.permission()?,
                    }),
                )
                .await?;
                access
            }
            "share-role" => {
                let _ = web::share_list_with_role(
                    db,
                    events,
                    user,
                    Path(id),
                    Json(ShareListRole {
                        role_id: role()?,
                        permission: self.permission()?,
                    }),
                )
                .await?;
                access
            }
            "unshare-user" => {
                let _ =
                    web::unshare_list_from_user(db, events, user, Path((id, person()?))).await?;
                access
            }
            "unshare-group" => {
                let _ =
                    web::unshare_list_from_group(db, events, user, Path((id, group()?))).await?;
                access
            }
            "unshare-role" => {
                let _ = web::unshare_list_from_role(db, events, user, Path((id, role()?))).await?;
                access
            }
            _ => return Err(invalid()),
        };
        Ok(result)
    }
}

pub(crate) async fn update(
    State(state): State<WebState>,
    user: AuthDiscordUser,
    controller: Option<axum::Extension<crate::topcoat::rollout::Controller>>,
    headers: HeaderMap,
    Form(change): Form<Change>,
) -> Response {
    if !Rollout::configured().selected(&headers)
        && !controller.is_some_and(|c| c.list_sharing(&headers, &change.action))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if preferences::save::from_site(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if change.viewer != user.id {
        return Redirect::to("/groups?status=changed").into_response();
    }
    if change.is_list() && ultros_server_core::lists_readonly::lists_readonly() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let location = match change.apply(state, user).await {
        Ok(url) => url,
        Err(ApiError::BadRequest("Invalid sharing form")) => {
            return StatusCode::BAD_REQUEST.into_response();
        }
        Err(_) => change.failure(),
    };
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Redirect::to(&location),
    )
        .into_response()
}
