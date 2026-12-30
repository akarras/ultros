//! Roles inside a group, the group-membership invariant, and the DB side of
//! Discord membership sync.
//!
//! Invariant enforced here and in `lists.rs`'s group functions: every
//! `group_role_member` row has a matching `user_group_member` row. Adding to a
//! role adds to the group; removing from the group removes from every role.

use crate::{
    UltrosDb,
    common_type_conversions::{GroupRoleReturn, UserGroupSummaryReturn},
    entity::{discord_user, group_role, group_role_member, user_group, user_group_member},
};
use anyhow::Result;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend,
    EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait, RelationTrait,
    SqlErr, Statement, TransactionTrait, sea_query::OnConflict,
};
use std::collections::{HashMap, HashSet};
use thiserror::Error;
use ultros_api_types::user::group::{
    GroupMemberSource, GroupRoleSource, GroupRoleSyncState, GroupSource,
};

#[derive(Debug, Error)]
pub enum GroupError {
    #[error("Group not found")]
    NotFound,
    #[error("Role not found")]
    RoleNotFound,
    #[error("{0}")]
    Forbidden(&'static str),
    #[error("{0}")]
    BadRequest(&'static str),
    #[error("That member is managed by Discord; change their Discord role instead")]
    ManagedByDiscord,
    #[error("That role is managed by Discord; its members come from the Discord role")]
    RoleManagedByDiscord,
}

/// A Discord-backed role that reconciliation should keep in step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedRole {
    pub role_id: i32,
    pub group_id: i32,
    pub discord_role_id: i64,
}

/// A Discord-backed role and whether it is currently orphaned, so a reconcile
/// can tell "stopped syncing" from "never synced" and put the former back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordBackedRole {
    pub role: SyncedRole,
    pub orphaned: bool,
}

/// The changes reconciliation (or a gateway event) wants applied to one role.
#[derive(Debug, Clone, Default)]
pub struct RoleSyncPlan {
    pub role_id: i32,
    /// `(discord user id, display name)`.
    pub adds: Vec<(i64, String)>,
    pub removes: Vec<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncSummary {
    /// A snapshot lost its revision fence or sync eligibility and was not applied.
    pub discarded: bool,
    pub added: usize,
    pub removed: usize,
    /// Members who left the group entirely because they held no other
    /// synced role and were themselves sync-added.
    pub left_group: usize,
    /// Members who held no other synced role but held a manual role, so
    /// their membership was handed over to `Manual` instead of being
    /// removed.
    pub handed_over: usize,
}

/// Both member-search paths cap at ten rows; the spec fixes the number so the
/// picker looks the same whether it is backed by Discord or by our own table.
pub const MEMBER_SEARCH_LIMIT: u64 = 10;

/// How many rows one `refresh_member_display_names` statement carries. Sized
/// to keep the parameter count well inside Postgres' 65535 limit (two bound
/// parameters per row) while still making a whole-server refresh a handful of
/// round trips rather than thousands.
const DISPLAY_NAME_REFRESH_CHUNK: usize = 500;

/// Neutralise the wildcards a user can type so `%` in a search box matches a
/// literal `%` instead of every row. Postgres `LIKE`/`ILIKE` take `\` as the
/// default escape character, so the backslash itself has to be doubled first.
pub(crate) fn escape_like(query: &str) -> String {
    query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn clean_role_name(name: String) -> Result<String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(GroupError::BadRequest("Role name cannot be blank").into());
    }
    if name.chars().count() > 100 {
        return Err(GroupError::BadRequest("Role name is too long").into());
    }
    Ok(name)
}

impl UltrosDb {
    async fn load_owned_group(&self, group_id: i32, owner_id: i64) -> Result<user_group::Model> {
        let group = user_group::Entity::find_by_id(group_id)
            .one(&self.db)
            .await?
            .ok_or(GroupError::NotFound)?;
        Self::check_group_owner(group, owner_id)
    }

    // Changing the set of imported roles must serialize with snapshots and
    // guild removal, which take the same lock before touching role rows.
    async fn lock_owned_group(
        txn: &DatabaseTransaction,
        group_id: i32,
        owner_id: i64,
    ) -> Result<user_group::Model> {
        let group = user_group::Entity::find_by_id(group_id)
            .lock_exclusive()
            .one(txn)
            .await?
            .ok_or(GroupError::NotFound)?;
        Self::check_group_owner(group, owner_id)
    }

    fn check_group_owner(group: user_group::Model, owner_id: i64) -> Result<user_group::Model> {
        if group.owner_id != owner_id {
            return Err(GroupError::Forbidden("Only the group owner can manage roles").into());
        }
        Ok(group)
    }

    async fn require_group_member(
        &self,
        group_id: i32,
        user_id: i64,
    ) -> Result<(user_group::Model, Option<GroupMemberSource>)> {
        let group = user_group::Entity::find_by_id(group_id)
            .one(&self.db)
            .await?
            .ok_or(GroupError::NotFound)?;
        if group.owner_id == user_id {
            return Ok((group, None));
        }
        let member = user_group_member::Entity::find_by_id((group_id, user_id))
            .one(&self.db)
            .await?
            .ok_or(GroupError::Forbidden("You must be a member of the group"))?;
        Ok((group, Some(GroupMemberSource::from(member.source))))
    }

    async fn load_role_in_group(&self, group_id: i32, role_id: i32) -> Result<group_role::Model> {
        group_role::Entity::find_by_id(role_id)
            .filter(group_role::Column::GroupId.eq(group_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| GroupError::RoleNotFound.into())
    }

    /// The group, but only for its owner. The HTTP layer needs the row itself
    /// (`guild_id`, `frozen_reason`) before it can decide whether a request
    /// goes to Discord or stays local, and it must not leak a group's
    /// existence to a non-owner, so the check and the fetch belong together.
    pub async fn get_owned_group(&self, group_id: i32, owner_id: i64) -> Result<user_group::Model> {
        self.load_owned_group(group_id, owner_id).await
    }

    /// Owner-only candidate search for a group with no Discord link: a
    /// case-insensitive prefix match over people who have logged into Ultros.
    /// Capped at [`MEMBER_SEARCH_LIMIT`] to match Discord's own search.
    pub async fn search_group_member_candidates(
        &self,
        group_id: i32,
        owner_id: i64,
        query: &str,
    ) -> Result<Vec<discord_user::Model>> {
        self.load_owned_group(group_id, owner_id).await?;
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        Ok(discord_user::Entity::find()
            .filter(discord_user::Column::Username.ilike(format!("{}%", escape_like(query))))
            .order_by_asc(discord_user::Column::Username)
            .limit(MEMBER_SEARCH_LIMIT)
            .all(&self.db)
            .await?)
    }

    /// Which of these Discord ids already have an Ultros account. Drives the
    /// "not on Ultros yet" hint on Discord-backed member search; adding them
    /// still works, so this is a hint and not a filter.
    pub async fn discord_users_present(&self, user_ids: &[i64]) -> Result<HashSet<i64>> {
        if user_ids.is_empty() {
            return Ok(HashSet::new());
        }
        let ids: Vec<i64> = discord_user::Entity::find()
            .select_only()
            .column(discord_user::Column::Id)
            .filter(discord_user::Column::Id.is_in(user_ids.iter().copied()))
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(ids.into_iter().collect())
    }

    pub async fn create_group_role(
        &self,
        group_id: i32,
        owner_id: i64,
        name: String,
    ) -> Result<group_role::Model> {
        self.load_owned_group(group_id, owner_id).await?;
        let name = clean_role_name(name)?;
        // Manual roles sort after imported ones, which carry Discord's
        // position; a fresh manual role goes to the end.
        let next_position: Option<i32> = group_role::Entity::find()
            .select_only()
            .column_as(group_role::Column::Position.max(), "max_position")
            .filter(group_role::Column::GroupId.eq(group_id))
            .into_tuple()
            .one(&self.db)
            .await?
            .flatten();
        Ok(group_role::ActiveModel {
            id: Default::default(),
            group_id: ActiveValue::Set(group_id),
            name: ActiveValue::Set(name),
            discord_role_id: ActiveValue::Set(None),
            source: ActiveValue::Set(GroupRoleSource::Manual as i16),
            sync_state: ActiveValue::Set(GroupRoleSyncState::Synced as i16),
            last_synced_at: ActiveValue::Set(None),
            position: ActiveValue::Set(next_position.unwrap_or(0) + 1),
        }
        .insert(&self.db)
        .await?)
    }

    /// Import a Discord role into a guild-linked group. The caller has
    /// verified the role exists in the guild; this layer only knows ids.
    /// Membership is filled in by reconciliation, not here.
    pub async fn import_discord_role(
        &self,
        group_id: i32,
        owner_id: i64,
        discord_role_id: i64,
        name: String,
        position: i32,
    ) -> Result<group_role::Model> {
        let txn = self.db.begin().await?;
        let group = Self::lock_owned_group(&txn, group_id, owner_id).await?;
        if group.guild_id.is_none() || group.frozen_reason.is_some() {
            return Err(GroupError::BadRequest(
                "Only a group linked to a Discord server can import roles",
            )
            .into());
        }
        let name = clean_role_name(name)?;
        let already = group_role::Entity::find()
            .filter(group_role::Column::GroupId.eq(group_id))
            .filter(group_role::Column::DiscordRoleId.eq(discord_role_id))
            .one(&txn)
            .await?
            .is_some();
        if already {
            return Err(GroupError::BadRequest("That Discord role is already imported").into());
        }
        let role = group_role::ActiveModel {
            id: Default::default(),
            group_id: ActiveValue::Set(group_id),
            name: ActiveValue::Set(name),
            discord_role_id: ActiveValue::Set(Some(discord_role_id)),
            source: ActiveValue::Set(GroupRoleSource::DiscordRole as i16),
            sync_state: ActiveValue::Set(GroupRoleSyncState::Synced as i16),
            last_synced_at: ActiveValue::Set(None),
            position: ActiveValue::Set(position),
        }
        .insert(&txn)
        .await
        // Keep the unique index's error consistent with the pre-check.
        .map_err(|error| match error.sql_err() {
            Some(SqlErr::UniqueConstraintViolation(_)) => anyhow::Error::from(
                GroupError::BadRequest("That Discord role is already imported"),
            ),
            _ => anyhow::Error::from(error),
        })?;
        let revision = group.sync_revision + 1;
        let mut active: user_group::ActiveModel = group.into();
        active.source = ActiveValue::Set(GroupSource::DiscordGuildMirrored as i16);
        active.sync_revision = ActiveValue::Set(revision);
        active.update(&txn).await?;
        txn.commit().await?;
        Ok(role)
    }

    pub async fn rename_group_role(
        &self,
        group_id: i32,
        owner_id: i64,
        role_id: i32,
        name: String,
    ) -> Result<group_role::Model> {
        self.load_owned_group(group_id, owner_id).await?;
        let role = self.load_role_in_group(group_id, role_id).await?;
        let name = clean_role_name(name)?;
        let mut active: group_role::ActiveModel = role.into();
        active.name = ActiveValue::Set(name);
        Ok(active.update(&self.db).await?)
    }

    /// Delete a role. Members stay in the group; only the role goes. If it
    /// was the group's last synced role the group drops back to
    /// `DiscordGuild`, since sync no longer owns any of its membership.
    pub async fn delete_group_role(
        &self,
        group_id: i32,
        owner_id: i64,
        role_id: i32,
    ) -> Result<()> {
        let affected = self.group_list_ids(group_id, Some(role_id)).await;
        let txn = self.db.begin().await?;
        let group = Self::lock_owned_group(&txn, group_id, owner_id).await?;
        let role = group_role::Entity::find_by_id(role_id)
            .filter(group_role::Column::GroupId.eq(group_id))
            .one(&txn)
            .await?
            .ok_or(GroupError::RoleNotFound)?;
        let imported = GroupRoleSource::from(role.source) == GroupRoleSource::DiscordRole;
        if imported {
            // The role deletion cascades through its membership rows. Before
            // losing those ids, release just the members it alone managed.
            let held_role = group_role_member::Entity::find()
                .select_only()
                .column(group_role_member::Column::UserId)
                .filter(group_role_member::Column::RoleId.eq(role_id))
                .into_query();
            let managed_elsewhere = group_role_member::Entity::find()
                .select_only()
                .column(group_role_member::Column::UserId)
                .join(
                    sea_orm::JoinType::InnerJoin,
                    group_role_member::Relation::GroupRole.def(),
                )
                .filter(group_role::Column::GroupId.eq(group_id))
                .filter(group_role::Column::Id.ne(role_id))
                .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
                .into_query();
            user_group_member::Entity::update_many()
                .col_expr(
                    user_group_member::Column::Source,
                    sea_orm::sea_query::Expr::value(GroupMemberSource::Manual as i16),
                )
                .filter(user_group_member::Column::GroupId.eq(group_id))
                .filter(user_group_member::Column::Source.eq(GroupMemberSource::Synced as i16))
                .filter(user_group_member::Column::UserId.in_subquery(held_role))
                .filter(user_group_member::Column::UserId.not_in_subquery(managed_elsewhere))
                .exec(&txn)
                .await?;
        }
        group_role::Entity::delete_by_id(role_id).exec(&txn).await?;
        if imported {
            let remaining_synced = group_role::Entity::find()
                .filter(group_role::Column::GroupId.eq(group_id))
                .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
                .count(&txn)
                .await?;
            let revision = group.sync_revision + 1;
            let mut active: user_group::ActiveModel = group.into();
            active.sync_revision = ActiveValue::Set(revision);
            if remaining_synced == 0 {
                active.source = ActiveValue::Set(GroupSource::DiscordGuild as i16);
            }
            active.update(&txn).await?;
        }
        txn.commit().await?;
        self.notify_list_access(affected).await;
        Ok(())
    }

    /// Roles of a group with member counts, for members of that group.
    pub async fn get_group_roles(
        &self,
        group_id: i32,
        user_id: i64,
    ) -> Result<Vec<GroupRoleReturn>> {
        self.require_group_member(group_id, user_id).await?;
        self.group_roles_with_counts(group_id).await
    }

    async fn group_roles_with_counts(&self, group_id: i32) -> Result<Vec<GroupRoleReturn>> {
        let roles = group_role::Entity::find()
            .filter(group_role::Column::GroupId.eq(group_id))
            .order_by_asc(group_role::Column::Position)
            .order_by_asc(group_role::Column::Id)
            .all(&self.db)
            .await?;
        let counts: Vec<(i32, i64)> = group_role_member::Entity::find()
            .select_only()
            .column(group_role_member::Column::RoleId)
            .column_as(group_role_member::Column::UserId.count(), "member_count")
            .join(
                sea_orm::JoinType::InnerJoin,
                group_role_member::Relation::GroupRole.def(),
            )
            .filter(group_role::Column::GroupId.eq(group_id))
            .group_by(group_role_member::Column::RoleId)
            .into_tuple()
            .all(&self.db)
            .await?;
        let counts: HashMap<i32, i64> = counts.into_iter().collect();
        Ok(roles
            .into_iter()
            .map(|role| {
                let count = counts.get(&role.id).copied().unwrap_or(0);
                GroupRoleReturn(role, count)
            })
            .collect())
    }

    pub async fn get_group_role_members(
        &self,
        group_id: i32,
        user_id: i64,
        role_id: i32,
    ) -> Result<Vec<crate::common_type_conversions::UserGroupMemberReturn>> {
        self.require_group_member(group_id, user_id).await?;
        self.load_role_in_group(group_id, role_id).await?;
        let in_role: HashSet<i64> = group_role_member::Entity::find()
            .select_only()
            .column(group_role_member::Column::UserId)
            .filter(group_role_member::Column::RoleId.eq(role_id))
            .into_tuple()
            .all(&self.db)
            .await?
            .into_iter()
            .collect();
        Ok(self
            .get_group_members(group_id, user_id)
            .await?
            .into_iter()
            .filter(|m| in_role.contains(&m.0.user_id))
            .collect())
    }

    /// Owner adds a user to a manual role. The user joins the group as a
    /// `Manual` member if they were not already in it (the invariant).
    pub async fn add_group_role_member(
        &self,
        group_id: i32,
        owner_id: i64,
        role_id: i32,
        user_id: i64,
    ) -> Result<()> {
        self.add_group_role_member_with_name(group_id, owner_id, role_id, user_id, None)
            .await
    }

    /// Add a Discord search result, including someone who has not logged in.
    pub async fn add_group_role_member_with_name(
        &self,
        group_id: i32,
        owner_id: i64,
        role_id: i32,
        user_id: i64,
        display_name: Option<String>,
    ) -> Result<()> {
        self.load_owned_group(group_id, owner_id).await?;
        let role = self.load_role_in_group(group_id, role_id).await?;
        if GroupRoleSource::from(role.source) == GroupRoleSource::DiscordRole {
            return Err(GroupError::RoleManagedByDiscord.into());
        }
        let txn = self.db.begin().await?;
        if user_id != owner_id
            && let Some(username) = display_name
        {
            discord_user::Entity::insert(discord_user::ActiveModel {
                id: ActiveValue::Set(user_id),
                username: ActiveValue::Set(username),
            })
            .on_conflict(
                OnConflict::column(discord_user::Column::Id)
                    .update_column(discord_user::Column::Id)
                    .to_owned(),
            )
            .exec(&txn)
            .await?;
        }
        ensure_group_member(&txn, group_id, user_id, GroupMemberSource::Manual).await?;
        insert_role_member(&txn, role_id, user_id).await?;
        txn.commit().await?;
        self.notify_group_access(group_id).await;
        Ok(())
    }

    pub async fn remove_group_role_member(
        &self,
        group_id: i32,
        owner_id: i64,
        role_id: i32,
        user_id: i64,
    ) -> Result<()> {
        self.load_owned_group(group_id, owner_id).await?;
        let role = self.load_role_in_group(group_id, role_id).await?;
        if GroupRoleSource::from(role.source) == GroupRoleSource::DiscordRole {
            return Err(GroupError::RoleManagedByDiscord.into());
        }
        let removed = group_role_member::Entity::delete_by_id((role_id, user_id))
            .exec(&self.db)
            .await?;
        if removed.rows_affected > 0 {
            self.notify_list_access(self.group_list_ids(group_id, Some(role_id)).await)
                .await;
        }
        Ok(())
    }

    /// Half of the invariant: leaving the group leaves every role in it.
    pub(crate) async fn remove_user_from_all_roles_in_group(
        &self,
        txn: &DatabaseTransaction,
        group_id: i32,
        user_id: i64,
    ) -> Result<()> {
        let role_ids: Vec<i32> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::Id)
            .filter(group_role::Column::GroupId.eq(group_id))
            .into_tuple()
            .all(txn)
            .await?;
        if role_ids.is_empty() {
            return Ok(());
        }
        group_role_member::Entity::delete_many()
            .filter(group_role_member::Column::UserId.eq(user_id))
            .filter(group_role_member::Column::RoleId.is_in(role_ids))
            .exec(txn)
            .await?;
        Ok(())
    }

    pub async fn guild_has_synced_roles(&self, guild_id: i64) -> Result<bool> {
        Ok(!self.synced_roles_for_guild(guild_id).await?.is_empty())
    }

    /// Every guild a reconcile cycle should walk.
    ///
    /// Orphaned roles count. Orphaning is one anomalous roles listing away,
    /// and if an orphaned role also excluded its guild from the cycle then a
    /// single bad response would switch sync off for good, with no way back
    /// short of deleting and re-importing the role. Including these guilds is
    /// what lets [`restore_roles`](Self::restore_roles) put one back into
    /// service when its Discord role turns up again. A guild whose roles are
    /// all genuinely gone costs one roles listing per cycle and stops there.
    pub async fn guilds_with_discord_roles(&self) -> Result<Vec<i64>> {
        let ids: Vec<i64> = user_group::Entity::find()
            .select_only()
            .column(user_group::Column::GuildId)
            .distinct()
            .join(
                sea_orm::JoinType::InnerJoin,
                user_group::Relation::GroupRole.def(),
            )
            .filter(user_group::Column::GuildId.is_not_null())
            .filter(user_group::Column::FrozenReason.is_null())
            .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(ids)
    }

    /// Every Discord-backed role of a guild, orphaned ones included, which is
    /// what reconciliation needs to decide which are still live.
    pub async fn discord_roles_for_guild(&self, guild_id: i64) -> Result<Vec<DiscordBackedRole>> {
        let rows: Vec<(i32, i32, i64, i16)> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::Id)
            .column(group_role::Column::GroupId)
            .column(group_role::Column::DiscordRoleId)
            .column(group_role::Column::SyncState)
            .join(
                sea_orm::JoinType::InnerJoin,
                group_role::Relation::UserGroup.def(),
            )
            .filter(user_group::Column::GuildId.eq(guild_id))
            .filter(user_group::Column::FrozenReason.is_null())
            .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
            .filter(group_role::Column::DiscordRoleId.is_not_null())
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(
                |(role_id, group_id, discord_role_id, sync_state)| DiscordBackedRole {
                    role: SyncedRole {
                        role_id,
                        group_id,
                        discord_role_id,
                    },
                    orphaned: GroupRoleSyncState::from(sync_state) == GroupRoleSyncState::Orphaned,
                },
            )
            .collect())
    }

    /// Put orphaned roles back into service, because Discord listed their
    /// roles again.
    ///
    /// Orphaning is cheap to do and, without this, permanent: nothing else in
    /// the codebase ever writes `Synced` after role creation. A role that was
    /// orphaned by a bad roles listing — or by a `GuildRoleDelete` for a role
    /// that came back — recovers on the next cycle instead of needing the
    /// owner to notice and re-import.
    pub async fn restore_roles(&self, role_ids: Vec<i32>) -> Result<usize> {
        if role_ids.is_empty() {
            return Ok(0);
        }
        self.set_role_sync_state(role_ids, GroupRoleSyncState::Synced)
            .await
    }

    /// All role-state writers take the same group lock as membership apply.
    async fn set_role_sync_state(
        &self,
        role_ids: Vec<i32>,
        state: GroupRoleSyncState,
    ) -> Result<usize> {
        let txn = self.db.begin().await?;
        let groups: Vec<i32> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::GroupId)
            .distinct()
            .filter(group_role::Column::Id.is_in(role_ids.clone()))
            .order_by_asc(group_role::Column::GroupId)
            .into_tuple()
            .all(&txn)
            .await?;
        let mut changed = 0;
        for group_id in groups {
            let Some(group) = user_group::Entity::find_by_id(group_id)
                .lock_exclusive()
                .one(&txn)
                .await?
            else {
                continue;
            };
            if group.guild_id.is_none() || group.frozen_reason.is_some() {
                continue;
            }
            let result = group_role::Entity::update_many()
                .col_expr(
                    group_role::Column::SyncState,
                    sea_orm::sea_query::Expr::value(state as i16),
                )
                .filter(group_role::Column::GroupId.eq(group_id))
                .filter(group_role::Column::Id.is_in(role_ids.clone()))
                .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
                .filter(group_role::Column::SyncState.ne(state as i16))
                .exec(&txn)
                .await?;
            if result.rows_affected > 0 {
                let revision = group.sync_revision + 1;
                let mut active: user_group::ActiveModel = group.into();
                active.sync_revision = ActiveValue::Set(revision);
                active.update(&txn).await?;
            }
            changed += result.rows_affected as usize;
        }
        txn.commit().await?;
        Ok(changed)
    }

    pub async fn synced_roles_for_guild(&self, guild_id: i64) -> Result<Vec<SyncedRole>> {
        let rows: Vec<(i32, i32, i64)> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::Id)
            .column(group_role::Column::GroupId)
            .column(group_role::Column::DiscordRoleId)
            .join(
                sea_orm::JoinType::InnerJoin,
                group_role::Relation::UserGroup.def(),
            )
            .filter(user_group::Column::GuildId.eq(guild_id))
            .filter(user_group::Column::FrozenReason.is_null())
            .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
            .filter(group_role::Column::SyncState.eq(GroupRoleSyncState::Synced as i16))
            .filter(group_role::Column::DiscordRoleId.is_not_null())
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|(role_id, group_id, discord_role_id)| SyncedRole {
                role_id,
                group_id,
                discord_role_id,
            })
            .collect())
    }

    pub async fn role_member_ids(&self, role_id: i32) -> Result<HashSet<i64>> {
        let ids: Vec<i64> = group_role_member::Entity::find()
            .select_only()
            .column(group_role_member::Column::UserId)
            .filter(group_role_member::Column::RoleId.eq(role_id))
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(ids.into_iter().collect())
    }

    /// Apply reconciliation output for one group in a single transaction.
    ///
    /// Adds upsert the user's row (refreshing the display name), join the
    /// role, and join the group as `Synced` if not already a member. Removes
    /// leave the role; a user who then holds no synced role in the group
    /// leaves the group too, unless they still hold a manual role in it, in
    /// which case their membership is handed over to `Manual` instead.
    /// Manual members are never removed. Every `plan.role_id` must belong to
    /// `group_id`, or the whole call is rejected with `RoleNotFound`.
    ///
    /// For a plan built from a point-in-time snapshot of Discord, use
    /// [`apply_role_sync_from_snapshot`](Self::apply_role_sync_from_snapshot)
    /// instead. This entry point is for plans about what Discord says *right
    /// now* — a gateway event about one member — where there is no staleness
    /// to guard against.
    pub async fn apply_role_sync(
        &self,
        group_id: i32,
        plans: Vec<RoleSyncPlan>,
    ) -> Result<SyncSummary> {
        self.apply_role_sync_inner(group_id, plans, None).await
    }

    /// Capture before Discord requests; every applied sync advances this fence.
    pub async fn group_sync_revision(&self, group_id: i32) -> Result<i64> {
        Ok(user_group::Entity::find_by_id(group_id)
            .one(&self.db)
            .await?
            .ok_or(GroupError::NotFound)?
            .sync_revision)
    }

    /// Discard a snapshot in full if a newer sync or freeze committed since
    /// its revision was captured. In particular, stale adds cannot undo revocation.
    pub async fn apply_role_sync_from_snapshot(
        &self,
        group_id: i32,
        plans: Vec<RoleSyncPlan>,
        expected_revision: i64,
    ) -> Result<SyncSummary> {
        self.apply_role_sync_inner(group_id, plans, Some(expected_revision))
            .await
    }

    async fn apply_role_sync_inner(
        &self,
        group_id: i32,
        plans: Vec<RoleSyncPlan>,
        expected_revision: Option<i64>,
    ) -> Result<SyncSummary> {
        let mut summary = SyncSummary::default();
        let txn = self.db.begin().await?;
        let group = user_group::Entity::find_by_id(group_id)
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(GroupError::NotFound)?;
        if group.guild_id.is_none()
            || group.frozen_reason.is_some()
            || expected_revision.is_some_and(|revision| revision != group.sync_revision)
        {
            summary.discarded = expected_revision.is_some();
            return Ok(summary);
        }

        let group_role_ids: HashSet<i32> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::Id)
            .filter(group_role::Column::GroupId.eq(group_id))
            .into_tuple()
            .all(&txn)
            .await?
            .into_iter()
            .collect();
        if plans.iter().any(|p| !group_role_ids.contains(&p.role_id)) {
            return Err(GroupError::RoleNotFound.into());
        }

        let eligible: HashSet<i32> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::Id)
            .filter(group_role::Column::GroupId.eq(group_id))
            .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
            .filter(group_role::Column::SyncState.eq(GroupRoleSyncState::Synced as i16))
            .into_tuple()
            .all(&txn)
            .await?
            .into_iter()
            .collect();
        let plans: Vec<_> = plans
            .into_iter()
            .filter(|plan| eligible.contains(&plan.role_id))
            .collect();
        // Even an already-absent removal carries newer negative information.
        let next_revision = group.sync_revision + 1;
        let mut active: user_group::ActiveModel = group.into();
        active.sync_revision = ActiveValue::Set(next_revision);
        active.update(&txn).await?;

        let mut touched_roles = Vec::with_capacity(plans.len());
        let mut removed_users: HashSet<i64> = HashSet::new();

        for plan in plans {
            touched_roles.push(plan.role_id);
            for (user_id, display_name) in plan.adds {
                discord_user::Entity::insert(discord_user::ActiveModel {
                    id: ActiveValue::Set(user_id),
                    username: ActiveValue::Set(display_name),
                })
                .on_conflict(
                    OnConflict::column(discord_user::Column::Id)
                        .update_column(discord_user::Column::Username)
                        .to_owned(),
                )
                .exec(&txn)
                .await?;
                ensure_group_member(&txn, group_id, user_id, GroupMemberSource::Synced).await?;
                insert_role_member(&txn, plan.role_id, user_id).await?;
                summary.added += 1;
            }
            if !plan.removes.is_empty() {
                let result = group_role_member::Entity::delete_many()
                    .filter(group_role_member::Column::RoleId.eq(plan.role_id))
                    .filter(group_role_member::Column::UserId.is_in(plan.removes.clone()))
                    .exec(&txn)
                    .await?;
                summary.removed += result.rows_affected as usize;
                removed_users.extend(plan.removes);
            }
        }

        if !removed_users.is_empty() {
            // Users still holding any synced role in this group stay.
            let still_synced: Vec<i64> = group_role_member::Entity::find()
                .select_only()
                .column(group_role_member::Column::UserId)
                .distinct()
                .join(
                    sea_orm::JoinType::InnerJoin,
                    group_role_member::Relation::GroupRole.def(),
                )
                .filter(group_role::Column::GroupId.eq(group_id))
                .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
                .filter(group_role_member::Column::UserId.is_in(removed_users.iter().copied()))
                .into_tuple()
                .all(&txn)
                .await?;
            let still_synced: HashSet<i64> = still_synced.into_iter().collect();

            // Of the rest, anyone still holding a manual role in this group
            // gets handed over to the owner's manual placement instead of
            // being evicted.
            let remaining: Vec<i64> = removed_users
                .into_iter()
                .filter(|id| !still_synced.contains(id))
                .collect();
            let still_manual: Vec<i64> = if remaining.is_empty() {
                Vec::new()
            } else {
                group_role_member::Entity::find()
                    .select_only()
                    .column(group_role_member::Column::UserId)
                    .distinct()
                    .join(
                        sea_orm::JoinType::InnerJoin,
                        group_role_member::Relation::GroupRole.def(),
                    )
                    .filter(group_role::Column::GroupId.eq(group_id))
                    .filter(group_role::Column::Source.eq(GroupRoleSource::Manual as i16))
                    .filter(group_role_member::Column::UserId.is_in(remaining.iter().copied()))
                    .into_tuple()
                    .all(&txn)
                    .await?
            };
            let still_manual: HashSet<i64> = still_manual.into_iter().collect();

            let handed_over: Vec<i64> = remaining
                .iter()
                .copied()
                .filter(|id| still_manual.contains(id))
                .collect();
            if !handed_over.is_empty() {
                let result = user_group_member::Entity::update_many()
                    .col_expr(
                        user_group_member::Column::Source,
                        sea_orm::sea_query::Expr::value(GroupMemberSource::Manual as i16),
                    )
                    .filter(user_group_member::Column::GroupId.eq(group_id))
                    .filter(user_group_member::Column::UserId.is_in(handed_over.iter().copied()))
                    .filter(user_group_member::Column::Source.eq(GroupMemberSource::Synced as i16))
                    .exec(&txn)
                    .await?;
                summary.handed_over = result.rows_affected as usize;
            }

            let candidates: Vec<i64> = remaining
                .into_iter()
                .filter(|id| !still_manual.contains(id))
                .collect();
            if !candidates.is_empty() {
                let result = user_group_member::Entity::delete_many()
                    .filter(user_group_member::Column::GroupId.eq(group_id))
                    .filter(user_group_member::Column::UserId.is_in(candidates))
                    .filter(user_group_member::Column::Source.eq(GroupMemberSource::Synced as i16))
                    .exec(&txn)
                    .await?;
                summary.left_group = result.rows_affected as usize;
            }
        }

        // A gateway update covers one member, even though it touches every
        // role. Only a committed Discord snapshot completes a reconciliation
        // or the first sync of an imported role.
        if expected_revision.is_some() && !touched_roles.is_empty() {
            group_role::Entity::update_many()
                .col_expr(
                    group_role::Column::LastSyncedAt,
                    sea_orm::sea_query::Expr::value(chrono::Utc::now()),
                )
                .filter(group_role::Column::Id.is_in(touched_roles))
                .exec(&txn)
                .await?;
        }

        txn.commit().await?;
        if summary.added != 0 || summary.removed != 0 || summary.left_group != 0 {
            self.notify_group_access(group_id).await;
        }
        Ok(summary)
    }

    /// Refresh the stored display name of users we already have a row for.
    ///
    /// Reconciliation is the only place that sees a member's current Discord
    /// name outside of login, so without this a member who renames themselves
    /// keeps a stale name everywhere they appear until they next log in.
    /// [`apply_role_sync`](Self::apply_role_sync) already refreshes the names
    /// it adds; this covers the members it did not have to touch, which in a
    /// steady-state guild is nearly all of them.
    ///
    /// Uses `UPDATE ... FROM (VALUES ...)` rather than an upsert so unknown or
    /// concurrently deleted users are skipped and never recreated in
    /// `discord_user`.
    pub async fn refresh_member_display_names(&self, users: &[(i64, String)]) -> Result<()> {
        // One statement per chunk rather than per user: a whole-server role on
        // a large guild is thousands of rows, and this runs on every cycle.
        for chunk in users.chunks(DISPLAY_NAME_REFRESH_CHUNK) {
            let mut values = Vec::with_capacity(chunk.len() * 2);
            let mut tuples = Vec::with_capacity(chunk.len());
            for (idx, (id, username)) in chunk.iter().enumerate() {
                let p = idx * 2;
                tuples.push(format!("(${}::bigint, ${}::text)", p + 1, p + 2));
                values.push((*id).into());
                values.push(username.clone().into());
            }
            self.db
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    format!(
                        "UPDATE discord_user AS u \
                         SET username = v.username \
                         FROM (VALUES {}) AS v(id, username) \
                         WHERE u.id = v.id",
                        tuples.join(", ")
                    ),
                    values,
                ))
                .await?;
        }
        Ok(())
    }

    /// The Discord role behind a synced role was deleted. Members are kept;
    /// the role just stops updating.
    pub async fn mark_role_orphaned(&self, guild_id: i64, discord_role_id: i64) -> Result<()> {
        let role_ids: Vec<i32> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::Id)
            .join(
                sea_orm::JoinType::InnerJoin,
                group_role::Relation::UserGroup.def(),
            )
            .filter(user_group::Column::GuildId.eq(guild_id))
            .filter(group_role::Column::DiscordRoleId.eq(discord_role_id))
            .into_tuple()
            .all(&self.db)
            .await?;
        if role_ids.is_empty() {
            return Ok(());
        }
        self.set_role_sync_state(role_ids, GroupRoleSyncState::Orphaned)
            .await?;
        Ok(())
    }

    /// Everything the group page needs in one round trip: the group itself,
    /// its roles with member counts, and the group's own member count.
    pub async fn get_group_detail(
        &self,
        group_id: i32,
        user_id: i64,
    ) -> Result<(user_group::Model, Vec<GroupRoleReturn>, i64)> {
        let (group, roles, count, _) = self
            .get_group_detail_with_membership(group_id, user_id)
            .await?;
        Ok((group, roles, count))
    }

    /// Keep the viewer's membership source from authorization so tabs that
    /// omit the roster can still offer Leave. Owners cannot leave.
    pub async fn get_group_detail_with_membership(
        &self,
        group_id: i32,
        user_id: i64,
    ) -> Result<(
        user_group::Model,
        Vec<GroupRoleReturn>,
        i64,
        Option<GroupMemberSource>,
    )> {
        let (group, membership) = self.require_group_member(group_id, user_id).await?;
        let roles = self.group_roles_with_counts(group_id).await?;
        let member_count = self
            .group_member_counts(&[group_id])
            .await?
            .remove(&group_id)
            .unwrap_or(0);
        Ok((group, roles, member_count, membership))
    }

    /// Member counts for a batch of groups, e.g. for the group summary list.
    pub async fn group_member_counts(&self, group_ids: &[i32]) -> Result<HashMap<i32, i64>> {
        if group_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows: Vec<(i32, i64)> = user_group_member::Entity::find()
            .select_only()
            .column(user_group_member::Column::GroupId)
            .column_as(user_group_member::Column::UserId.count(), "member_count")
            .filter(user_group_member::Column::GroupId.is_in(group_ids.iter().copied()))
            .group_by(user_group_member::Column::GroupId)
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(rows.into_iter().collect())
    }

    /// Role counts for a batch of groups, the other half of a group card.
    /// Separate from `get_group_roles` because the grid needs one number per
    /// group, not every role of every group with its own member count.
    pub async fn group_role_counts(&self, group_ids: &[i32]) -> Result<HashMap<i32, i64>> {
        if group_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows: Vec<(i32, i64)> = group_role::Entity::find()
            .select_only()
            .column(group_role::Column::GroupId)
            .column_as(group_role::Column::Id.count(), "role_count")
            .filter(group_role::Column::GroupId.is_in(group_ids.iter().copied()))
            .group_by(group_role::Column::GroupId)
            .into_tuple()
            .all(&self.db)
            .await?;
        Ok(rows.into_iter().collect())
    }

    /// The user's groups with the counts their cards show, in three queries
    /// total rather than a `get_group_detail` round trip per group.
    ///
    /// Membership is already implied by `get_groups_for_user`, so the counts
    /// need no further permission check.
    pub async fn get_group_summaries_for_user(
        &self,
        user_id: i64,
    ) -> Result<Vec<UserGroupSummaryReturn>> {
        let groups = self.get_groups_for_user(user_id).await?;
        let group_ids: Vec<i32> = groups.iter().map(|group| group.id).collect();
        let member_counts = self.group_member_counts(&group_ids).await?;
        let role_counts = self.group_role_counts(&group_ids).await?;
        Ok(groups
            .into_iter()
            .map(|group| {
                let members = member_counts.get(&group.id).copied().unwrap_or(0);
                let roles = role_counts.get(&group.id).copied().unwrap_or(0);
                UserGroupSummaryReturn(group, members, roles)
            })
            .collect())
    }

    /// The bot left the guild. Unlink the group, keep every member, turn
    /// synced roles into orphaned manual roles, and record why. Returns the
    /// affected group id, or `None` if no group was linked to that guild.
    pub async fn freeze_group_for_guild(
        &self,
        guild_id: i64,
        reason: String,
    ) -> Result<Option<i32>> {
        let txn = self.db.begin().await?;
        let Some(group) = user_group::Entity::find()
            .filter(user_group::Column::GuildId.eq(guild_id))
            .lock_exclusive()
            .one(&txn)
            .await?
        else {
            return Ok(None);
        };
        group_role::Entity::update_many()
            .col_expr(
                group_role::Column::Source,
                sea_orm::sea_query::Expr::value(GroupRoleSource::Manual as i16),
            )
            .col_expr(
                group_role::Column::SyncState,
                sea_orm::sea_query::Expr::value(GroupRoleSyncState::Orphaned as i16),
            )
            .filter(group_role::Column::GroupId.eq(group.id))
            .filter(group_role::Column::Source.eq(GroupRoleSource::DiscordRole as i16))
            .exec(&txn)
            .await?;
        // There is no more Discord link to sync from, so a synced member's
        // membership becomes the owner's own to manage (and to remove).
        user_group_member::Entity::update_many()
            .col_expr(
                user_group_member::Column::Source,
                sea_orm::sea_query::Expr::value(GroupMemberSource::Manual as i16),
            )
            .filter(user_group_member::Column::GroupId.eq(group.id))
            .filter(user_group_member::Column::Source.eq(GroupMemberSource::Synced as i16))
            .exec(&txn)
            .await?;
        let mut active: user_group::ActiveModel = group.clone().into();
        active.sync_revision = ActiveValue::Set(group.sync_revision + 1);
        active.guild_id = ActiveValue::Set(None);
        active.source = ActiveValue::Set(GroupSource::Manual as i16);
        active.frozen_reason = ActiveValue::Set(Some(reason));
        active.update(&txn).await?;
        txn.commit().await?;
        Ok(Some(group.id))
    }
}

/// Insert the group membership if missing. An existing row is left alone so
/// a `Manual` member is never downgraded to `Synced` by a sync pass, and a
/// `Synced` member is only promoted by an explicit owner action elsewhere.
pub(crate) async fn ensure_group_member(
    txn: &DatabaseTransaction,
    group_id: i32,
    user_id: i64,
    source: GroupMemberSource,
) -> Result<()> {
    user_group_member::Entity::insert(user_group_member::ActiveModel {
        group_id: ActiveValue::Set(group_id),
        user_id: ActiveValue::Set(user_id),
        source: ActiveValue::Set(source as i16),
    })
    .on_conflict(
        OnConflict::columns([
            user_group_member::Column::GroupId,
            user_group_member::Column::UserId,
        ])
        // No-op update (a PK column set to itself) rather than `.do_nothing()`:
        // that helper is deprecated in this sea-orm version and denied by
        // `-D warnings`. This has the same effect as a silent no-op insert.
        .update_column(user_group_member::Column::UserId)
        .to_owned(),
    )
    .exec(txn)
    .await?;
    Ok(())
}

pub(crate) async fn insert_role_member(
    txn: &DatabaseTransaction,
    role_id: i32,
    user_id: i64,
) -> Result<()> {
    group_role_member::Entity::insert(group_role_member::ActiveModel {
        role_id: ActiveValue::Set(role_id),
        user_id: ActiveValue::Set(user_id),
        // An existing row keeps its original `added_at` (the conflict clause
        // below updates nothing), so re-affirming a membership does not make
        // it look newer than it is.
        added_at: ActiveValue::Set(chrono::Utc::now().into()),
    })
    .on_conflict(
        OnConflict::columns([
            group_role_member::Column::RoleId,
            group_role_member::Column::UserId,
        ])
        .update_column(group_role_member::Column::UserId)
        .to_owned(),
    )
    .exec(txn)
    .await?;
    Ok(())
}

/// Result of an atomic Postgres per-guild post-import reconciliation claim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PostImportSyncClaim {
    /// The caller won the cooldown window; Postgres durably recorded
    /// `follow_up_due_at = NOW()` so the reconcile remains recoverable until
    /// [`UltrosDb::complete_post_import_sync`] clears it after completion.
    ClaimedNow,
    /// Another post-import reconcile ran within the cooldown window. Postgres
    /// durably recorded `follow_up_due_at`, so the worker must schedule a single
    /// coalesced follow-up reconcile after `retry_after`.
    Deferred { retry_after: std::time::Duration },
}

/// Opaque Postgres timestamp token identifying one leased post-import sync run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostImportDueToken(chrono::DateTime<chrono::Utc>);

impl PostImportDueToken {
    /// Construct a synthetic token from Unix microseconds (for unit tests).
    pub fn from_unix_micros(micros: i64) -> Self {
        Self(
            chrono::DateTime::from_timestamp_micros(micros)
                .expect("valid unix microsecond timestamp"),
        )
    }
}

/// Result of attempting to begin a due durable post-import reconciliation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FollowUpLease {
    /// This worker refreshed `claimed_at` and acquired a durable run token
    /// (`due_token`, kept non-null in `follow_up_due_at` until
    /// [`UltrosDb::complete_post_import_sync`] succeeds).
    Ready { due_token: PostImportDueToken },
    /// A follow-up is still pending in Postgres, but `follow_up_due_at` has not
    /// elapsed according to Postgres `NOW()` yet.
    NotYetDue(std::time::Duration),
    /// No pending follow-up exists for this guild.
    NonePending,
}

impl UltrosDb {
    /// Atomically claim the post-import reconciliation window for `guild_id` in
    /// Postgres, always leaving `follow_up_due_at` non-null until a reconcile
    /// actually completes via [`Self::complete_post_import_sync`].
    ///
    /// Using Postgres `NOW()` and row locking on `guild_id PRIMARY KEY` ensures
    /// concurrent calls serialize atomically and both the cooldown and pending
    /// work survive worker restarts, standby handoffs, and in-flight guild
    /// reconciles.
    pub async fn claim_post_import_sync(
        &self,
        guild_id: i64,
        cooldown: std::time::Duration,
    ) -> Result<PostImportSyncClaim> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        let cooldown_secs = cooldown.as_secs_f64().max(0.001);
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO guild_post_import_sync_claim (guild_id, claimed_at, follow_up_due_at)
                 VALUES ($1, NOW(), NOW())
                 ON CONFLICT (guild_id) DO UPDATE
                 SET
                     claimed_at = CASE
                         WHEN guild_post_import_sync_claim.claimed_at
                             + ($2::double precision * INTERVAL '1 second') <= NOW()
                         THEN NOW()
                         ELSE guild_post_import_sync_claim.claimed_at
                     END,
                     follow_up_due_at = CASE
                         WHEN guild_post_import_sync_claim.claimed_at
                             + ($2::double precision * INTERVAL '1 second') <= NOW()
                         THEN NOW()
                         ELSE guild_post_import_sync_claim.claimed_at
                             + ($2::double precision * INTERVAL '1 second')
                     END
                 RETURNING
                     (claimed_at = follow_up_due_at) AS claimed_now,
                     GREATEST(
                         0.0,
                         EXTRACT(EPOCH FROM (follow_up_due_at - NOW()))
                     )::DOUBLE PRECISION AS retry_after_secs",
                [guild_id.into(), cooldown_secs.into()],
            ))
            .await?
            .ok_or_else(|| anyhow::anyhow!("claim_post_import_sync returned no row"))?;

        let claimed_now: bool = row.try_get("", "claimed_now")?;
        if claimed_now {
            Ok(PostImportSyncClaim::ClaimedNow)
        } else {
            let retry_after_secs: f64 = row.try_get("", "retry_after_secs")?;
            Ok(PostImportSyncClaim::Deferred {
                retry_after: std::time::Duration::from_secs_f64(retry_after_secs.max(0.0)),
            })
        }
    }

    /// Begin a due durable post-import reconciliation for `guild_id` WITHOUT
    /// clearing `follow_up_due_at`.
    ///
    /// Refreshes `claimed_at = NOW()` and stamps `follow_up_due_at = NOW()` as
    /// the run token returned in [`FollowUpLease::Ready`]. If a restart happens
    /// before reconciliation finishes, `follow_up_due_at` remains non-null for
    /// startup recovery; if another role is imported while reconciliation is
    /// running, [`Self::claim_post_import_sync`] advances `follow_up_due_at` so
    /// [`Self::complete_post_import_sync`] will not clear the newer work.
    pub async fn begin_due_post_import_sync(&self, guild_id: i64) -> Result<FollowUpLease> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        let leased = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE guild_post_import_sync_claim
                 SET claimed_at = NOW(), follow_up_due_at = NOW()
                 WHERE guild_id = $1
                   AND follow_up_due_at IS NOT NULL
                   AND follow_up_due_at <= NOW()
                 RETURNING follow_up_due_at",
                [guild_id.into()],
            ))
            .await?;
        if let Some(row) = leased {
            let due_token: chrono::DateTime<chrono::Utc> = row.try_get("", "follow_up_due_at")?;
            return Ok(FollowUpLease::Ready {
                due_token: PostImportDueToken(due_token),
            });
        }

        let pending = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT GREATEST(
                     0.0,
                     EXTRACT(EPOCH FROM (follow_up_due_at - NOW()))
                 )::DOUBLE PRECISION AS remaining_secs
                 FROM guild_post_import_sync_claim
                 WHERE guild_id = $1
                   AND follow_up_due_at IS NOT NULL",
                [guild_id.into()],
            ))
            .await?;
        match pending {
            Some(row) => {
                let remaining_secs: f64 = row.try_get("", "remaining_secs")?;
                Ok(FollowUpLease::NotYetDue(
                    std::time::Duration::from_secs_f64(remaining_secs.max(0.0)),
                ))
            }
            None => Ok(FollowUpLease::NonePending),
        }
    }

    /// Clear `follow_up_due_at` after reconciliation succeeds, ONLY if no newer
    /// post-import claim advanced `follow_up_due_at` past `due_token` while
    /// reconciliation was running.
    ///
    /// Returns `true` if the pending marker was cleared, or `false` if a newer
    /// import already scheduled follow-up work.
    pub async fn complete_post_import_sync(
        &self,
        guild_id: i64,
        due_token: PostImportDueToken,
    ) -> Result<bool> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        let cleared = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE guild_post_import_sync_claim
                 SET follow_up_due_at = NULL
                 WHERE guild_id = $1
                   AND follow_up_due_at = $2
                 RETURNING guild_id",
                [guild_id.into(), due_token.0.into()],
            ))
            .await?;
        Ok(cleared.is_some())
    }

    /// List all guilds that have a pending durable post-import follow-up, used
    /// at bot startup to recover follow-ups queued before a restart or standby
    /// handoff.
    pub async fn list_pending_post_import_follow_ups(
        &self,
    ) -> Result<Vec<(i64, std::time::Duration)>> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT
                     guild_id,
                     GREATEST(
                         0.0,
                         EXTRACT(EPOCH FROM (follow_up_due_at - NOW()))
                     )::DOUBLE PRECISION AS retry_after_secs
                 FROM guild_post_import_sync_claim
                 WHERE follow_up_due_at IS NOT NULL",
                [],
            ))
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let guild_id: i64 = row.try_get("", "guild_id")?;
            let retry_after_secs: f64 = row.try_get("", "retry_after_secs")?;
            out.push((
                guild_id,
                std::time::Duration::from_secs_f64(retry_after_secs.max(0.0)),
            ));
        }
        Ok(out)
    }
}

/// Live-DB tests. Run with a disposable database:
///
/// ```bash
/// cargo test -p ultros-db group_roles -- --ignored --test-threads=1
/// ```
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    pub(crate) async fn test_db() -> UltrosDb {
        UltrosDb::connect().await.expect("connect to test DB")
    }

    /// Ids start from the current time so re-running against the same
    /// database never collides with a previous run's rows.
    static NEXT_ID: AtomicI64 = AtomicI64::new(0);

    fn next_id() -> i64 {
        let base = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64;
        base + NEXT_ID.fetch_add(1, Ordering::Relaxed)
    }

    /// A real `discord_user` row, because `user_group_member.user_id` is a
    /// foreign key and synthetic ids would fail the insert.
    pub(crate) async fn fresh_user(db: &UltrosDb, label: &str) -> discord_user::Model {
        let id = next_id();
        db.get_or_create_discord_user(id as u64, format!("{label}-{id}"))
            .await
            .unwrap()
    }

    pub(crate) async fn group_with_owner(
        db: &UltrosDb,
    ) -> (user_group::Model, discord_user::Model) {
        let owner = fresh_user(db, "owner").await;
        let group = db
            .create_group("Roles test group".to_string(), owner.id)
            .await
            .unwrap();
        (group, owner)
    }

    pub(crate) async fn is_group_member(db: &UltrosDb, group_id: i32, user_id: i64) -> bool {
        user_group_member::Entity::find_by_id((group_id, user_id))
            .one(&db.db)
            .await
            .unwrap()
            .is_some()
    }

    pub(crate) async fn member_source(db: &UltrosDb, group_id: i32, user_id: i64) -> Option<i16> {
        user_group_member::Entity::find_by_id((group_id, user_id))
            .one(&db.db)
            .await
            .unwrap()
            .map(|m| m.source)
    }

    pub(crate) async fn is_role_member(db: &UltrosDb, role_id: i32, user_id: i64) -> bool {
        group_role_member::Entity::find_by_id((role_id, user_id))
            .one(&db.db)
            .await
            .unwrap()
            .is_some()
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn add_member_creates_the_user_row_when_given_a_display_name() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let unknown_id = next_id();

        db.add_group_member(group.id, owner.id, unknown_id, Some("Newcomer".to_string()))
            .await
            .unwrap();

        assert!(is_group_member(&db, group.id, unknown_id).await);
        let user = discord_user::Entity::find_by_id(unknown_id)
            .one(&db.db)
            .await
            .unwrap()
            .expect("discord_user row was upserted");
        assert_eq!(user.username, "Newcomer");
        assert_eq!(
            member_source(&db, group.id, unknown_id).await,
            Some(GroupMemberSource::Manual as i16)
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn add_member_without_display_name_still_fails_for_unknown_users() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let unknown_id = next_id();

        let result = db
            .add_group_member(group.id, owner.id, unknown_id, None)
            .await;

        assert!(
            result.is_err(),
            "no discord_user row and nothing to create one from"
        );
        assert!(!is_group_member(&db, group.id, unknown_id).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn removing_a_group_member_also_removes_their_role_memberships() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Crafters".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();
        assert!(is_role_member(&db, role.id, member.id).await);

        db.remove_group_member(group.id, owner.id, member.id)
            .await
            .unwrap();

        assert!(!is_group_member(&db, group.id, member.id).await);
        assert!(!is_role_member(&db, role.id, member.id).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn synced_members_cannot_be_removed_by_owner_or_themselves() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "synced").await;
        user_group_member::ActiveModel {
            group_id: ActiveValue::Set(group.id),
            user_id: ActiveValue::Set(member.id),
            source: ActiveValue::Set(GroupMemberSource::Synced as i16),
        }
        .insert(&db.db)
        .await
        .unwrap();

        let by_owner = db.remove_group_member(group.id, owner.id, member.id).await;
        let by_self = db.remove_group_member(group.id, member.id, member.id).await;

        assert!(matches!(
            by_owner.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::ManagedByDiscord)
        ));
        assert!(matches!(
            by_self.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::ManagedByDiscord)
        ));
        assert!(is_group_member(&db, group.id, member.id).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn get_group_members_reports_role_ids_and_source() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Officers".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        let members = db.get_group_members(group.id, owner.id).await.unwrap();
        let row = members
            .iter()
            .find(|m| m.0.user_id == member.id)
            .expect("member is listed");
        assert_eq!(row.2, vec![role.id]);
        assert_eq!(row.0.source, GroupMemberSource::Manual as i16);
        let owner_row = members.iter().find(|m| m.0.user_id == owner.id).unwrap();
        assert!(owner_row.2.is_empty());
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn only_the_owner_creates_roles() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        db.add_group_member(group.id, owner.id, member.id, None)
            .await
            .unwrap();

        let by_member = db
            .create_group_role(group.id, member.id, "Nope".to_string())
            .await;
        assert!(matches!(
            by_member.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::Forbidden(_))
        ));

        let role = db
            .create_group_role(group.id, owner.id, "Officers".to_string())
            .await
            .unwrap();
        assert_eq!(role.source, GroupRoleSource::Manual as i16);
        assert_eq!(role.sync_state, GroupRoleSyncState::Synced as i16);
        assert_eq!(role.discord_role_id, None);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn blank_role_names_are_rejected() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let result = db
            .create_group_role(group.id, owner.id, "   ".to_string())
            .await;
        assert!(matches!(
            result.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::BadRequest(_))
        ));
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn adding_to_a_role_adds_to_the_group_as_manual() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Crafters".to_string())
            .await
            .unwrap();
        assert!(!is_group_member(&db, group.id, member.id).await);

        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        assert!(is_role_member(&db, role.id, member.id).await);
        assert_eq!(
            member_source(&db, group.id, member.id).await,
            Some(GroupMemberSource::Manual as i16)
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn removing_from_a_role_keeps_group_membership() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Crafters".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        db.remove_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        assert!(!is_role_member(&db, role.id, member.id).await);
        assert!(is_group_member(&db, group.id, member.id).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn deleting_a_role_keeps_group_members() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Temp".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        db.delete_group_role(group.id, owner.id, role.id)
            .await
            .unwrap();

        assert!(is_group_member(&db, group.id, member.id).await);
        assert!(
            group_role::Entity::find_by_id(role.id)
                .one(&db.db)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn synced_roles_refuse_manual_membership_changes() {
        let db = test_db().await;
        let owner = fresh_user(&db, "owner").await;
        let guild_id = next_id();
        let group = db
            .create_group_from_guild("Guild group".to_string(), owner.id, guild_id, None)
            .await
            .unwrap();
        let member = fresh_user(&db, "member").await;
        let role = db
            .import_discord_role(group.id, owner.id, next_id(), "Raiders".to_string(), 5)
            .await
            .unwrap();
        assert_eq!(role.source, GroupRoleSource::DiscordRole as i16);

        let add = db
            .add_group_role_member(group.id, owner.id, role.id, member.id)
            .await;
        assert!(matches!(
            add.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::RoleManagedByDiscord)
        ));
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn importing_flips_group_source_and_deleting_the_last_import_flips_it_back() {
        let db = test_db().await;
        let owner = fresh_user(&db, "owner").await;
        let group = db
            .create_group_from_guild("Guild group".to_string(), owner.id, next_id(), None)
            .await
            .unwrap();
        assert_eq!(group.source, GroupSource::DiscordGuild as i16);

        let role = db
            .import_discord_role(group.id, owner.id, next_id(), "Raiders".to_string(), 1)
            .await
            .unwrap();
        let reloaded = user_group::Entity::find_by_id(group.id)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.source, GroupSource::DiscordGuildMirrored as i16);

        db.delete_group_role(group.id, owner.id, role.id)
            .await
            .unwrap();
        let reloaded = user_group::Entity::find_by_id(group.id)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.source, GroupSource::DiscordGuild as i16);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn importing_the_same_discord_role_twice_is_a_bad_request() {
        let db = test_db().await;
        let owner = fresh_user(&db, "owner").await;
        let group = db
            .create_group_from_guild("Guild group".to_string(), owner.id, next_id(), None)
            .await
            .unwrap();
        let discord_role_id = next_id();
        db.import_discord_role(group.id, owner.id, discord_role_id, "A".to_string(), 1)
            .await
            .unwrap();

        let again = db
            .import_discord_role(group.id, owner.id, discord_role_id, "A".to_string(), 1)
            .await;
        assert!(matches!(
            again.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::BadRequest(_))
        ));
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn manual_groups_cannot_import_discord_roles() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let result = db
            .import_discord_role(group.id, owner.id, next_id(), "A".to_string(), 1)
            .await;
        assert!(matches!(
            result.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::BadRequest(_))
        ));
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn get_group_roles_counts_members_and_is_member_gated() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let outsider = fresh_user(&db, "outsider").await;
        let role = db
            .create_group_role(group.id, owner.id, "Crafters".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        let roles = db.get_group_roles(group.id, member.id).await.unwrap();
        assert_eq!(roles.len(), 1);
        assert_eq!(roles[0].0.id, role.id);
        assert_eq!(roles[0].1, 1, "one member in the role");

        let denied = db.get_group_roles(group.id, outsider.id).await;
        assert!(matches!(
            denied.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::Forbidden(_))
        ));
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn rename_trims_and_rejects_blank() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let role = db
            .create_group_role(group.id, owner.id, "Old".to_string())
            .await
            .unwrap();

        let renamed = db
            .rename_group_role(group.id, owner.id, role.id, "  New  ".to_string())
            .await
            .unwrap();
        assert_eq!(renamed.name, "New");

        let blank = db
            .rename_group_role(group.id, owner.id, role.id, "".to_string())
            .await;
        assert!(blank.is_err());
    }

    async fn guild_group_with_synced_role(
        db: &UltrosDb,
    ) -> (
        user_group::Model,
        discord_user::Model,
        group_role::Model,
        i64,
    ) {
        let owner = fresh_user(db, "owner").await;
        let guild_id = next_id();
        let group = db
            .create_group_from_guild("Sync group".to_string(), owner.id, guild_id, None)
            .await
            .unwrap();
        let role = db
            .import_discord_role(group.id, owner.id, next_id(), "Raiders".to_string(), 1)
            .await
            .unwrap();
        (group, owner, role, guild_id)
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn apply_role_sync_adds_unknown_users_as_synced_members() {
        let db = test_db().await;
        let (group, _owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let newcomer = next_id();

        let summary = db
            .apply_role_sync(
                group.id,
                vec![RoleSyncPlan {
                    role_id: role.id,
                    adds: vec![(newcomer, "Raider One".to_string())],
                    removes: vec![],
                }],
            )
            .await
            .unwrap();

        assert_eq!(summary.added, 1);
        assert!(is_role_member(&db, role.id, newcomer).await);
        assert_eq!(
            member_source(&db, group.id, newcomer).await,
            Some(GroupMemberSource::Synced as i16)
        );
        let user = discord_user::Entity::find_by_id(newcomer)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.username, "Raider One");
        let after_event = db.load_role_in_group(group.id, role.id).await.unwrap();
        assert!(after_event.last_synced_at.is_none());
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn deleting_an_import_releases_only_members_without_other_discord_roles() {
        let db = test_db().await;
        let (group, owner, first, _guild) = guild_group_with_synced_role(&db).await;
        let before_import = db.group_sync_revision(group.id).await.unwrap();
        let second = db
            .import_discord_role(group.id, owner.id, next_id(), "Second".into(), 2)
            .await
            .unwrap();
        let single = next_id();
        let both = next_id();
        let plans = vec![
            RoleSyncPlan {
                role_id: first.id,
                adds: vec![(single, "Single".into()), (both, "Both".into())],
                removes: vec![],
            },
            RoleSyncPlan {
                role_id: second.id,
                adds: vec![(both, "Both".into())],
                removes: vec![],
            },
        ];
        let stale = db
            .apply_role_sync_from_snapshot(group.id, vec![plans[0].clone()], before_import)
            .await
            .unwrap();
        assert!(stale.discarded);
        db.apply_role_sync(group.id, plans.clone()).await.unwrap();
        let before_delete = db.group_sync_revision(group.id).await.unwrap();
        db.delete_group_role(group.id, owner.id, first.id)
            .await
            .unwrap();
        let stale = db
            .apply_role_sync_from_snapshot(group.id, plans, before_delete)
            .await
            .unwrap();
        assert!(stale.discarded);
        assert_eq!(
            member_source(&db, group.id, single).await,
            Some(GroupMemberSource::Manual as i16)
        );
        assert_eq!(
            member_source(&db, group.id, both).await,
            Some(GroupMemberSource::Synced as i16)
        );
        assert!(is_role_member(&db, second.id, both).await);
        db.remove_group_member(group.id, single, single)
            .await
            .unwrap();
        db.delete_group_role(group.id, owner.id, second.id)
            .await
            .unwrap();
        assert_eq!(
            member_source(&db, group.id, both).await,
            Some(GroupMemberSource::Manual as i16)
        );
        db.remove_group_member(group.id, owner.id, both)
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn only_a_committed_snapshot_advances_the_sync_time() {
        let db = test_db().await;
        let (group, _owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let plan = RoleSyncPlan {
            role_id: role.id,
            adds: vec![],
            removes: vec![],
        };
        let event = RoleSyncPlan {
            removes: vec![next_id()],
            ..plan.clone()
        };
        let revision = db.group_sync_revision(group.id).await.unwrap();
        db.apply_role_sync(group.id, vec![event.clone()])
            .await
            .unwrap();
        let stale = db
            .apply_role_sync_from_snapshot(group.id, vec![plan.clone()], revision)
            .await
            .unwrap();
        assert!(stale.discarded);
        let pending = db.load_role_in_group(group.id, role.id).await.unwrap();
        assert!(pending.last_synced_at.is_none());

        let revision = db.group_sync_revision(group.id).await.unwrap();
        db.apply_role_sync_from_snapshot(group.id, vec![plan], revision)
            .await
            .unwrap();
        let synced = db.load_role_in_group(group.id, role.id).await.unwrap();
        assert!(synced.last_synced_at.is_some());
        db.apply_role_sync(group.id, vec![event]).await.unwrap();
        let after_event = db.load_role_in_group(group.id, role.id).await.unwrap();
        assert_eq!(after_event.last_synced_at, synced.last_synced_at);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn apply_role_sync_refreshes_display_names() {
        let db = test_db().await;
        let (group, _owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let user = fresh_user(&db, "stale").await;

        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![(user.id, "Fresh Name".to_string())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();

        let reloaded = discord_user::Entity::find_by_id(user.id)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.username, "Fresh Name");
    }

    /// The members a sync pass does *not* have to touch still need their names
    /// kept current, which is the only thing that fixes a stale username for
    /// someone who has not logged in since they renamed themselves.
    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn bulk_refresh_updates_names_without_touching_membership() {
        let db = test_db().await;
        let (group, _owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let first = fresh_user(&db, "stale-one").await;
        let second = fresh_user(&db, "stale-two").await;
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![
                    (first.id, first.username.clone()),
                    (second.id, second.username.clone()),
                ],
                removes: vec![],
            }],
        )
        .await
        .unwrap();

        let deleted_id = next_id();
        db.refresh_member_display_names(&[
            (first.id, "Renamed One".to_string()),
            (second.id, "Renamed Two".to_string()),
            (deleted_id, "Deleted User".to_string()),
        ])
        .await
        .unwrap();

        for (id, expected) in [(first.id, "Renamed One"), (second.id, "Renamed Two")] {
            let reloaded = discord_user::Entity::find_by_id(id)
                .one(&db.db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(reloaded.username, expected);
        }
        assert!(
            discord_user::Entity::find_by_id(deleted_id)
                .one(&db.db)
                .await
                .unwrap()
                .is_none(),
            "display-name refresh must not recreate a deleted or absent discord_user row"
        );
        // Names are all it changes: nobody joins or leaves.
        assert_eq!(db.role_member_ids(role.id).await.unwrap().len(), 2);
        assert_eq!(
            db.group_member_counts(&[group.id])
                .await
                .unwrap()
                .remove(&group.id),
            Some(3),
            "the owner plus the two synced members"
        );
    }

    /// An empty refresh must not issue a statement at all — `insert_many` with
    /// no rows is not a valid query.
    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn refreshing_nothing_is_a_no_op() {
        let db = test_db().await;
        db.refresh_member_display_names(&[]).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn post_import_sync_claim_is_atomic_durable_and_queues_follow_up() {
        let db = test_db().await;
        let guild_id = next_id();
        let cooldown = std::time::Duration::from_millis(250);

        // 1. First claim wins immediately and leaves a durable pending row until completed.
        assert_eq!(
            db.claim_post_import_sync(guild_id, cooldown).await.unwrap(),
            PostImportSyncClaim::ClaimedNow
        );
        assert!(
            db.list_pending_post_import_follow_ups()
                .await
                .unwrap()
                .iter()
                .any(|(id, _)| *id == guild_id),
            "claimed work must remain recoverable in Postgres until reconciliation completes"
        );

        // 2. Begin first run -> gets durable run token without clearing follow_up_due_at.
        let FollowUpLease::Ready { due_token: token_1 } =
            db.begin_due_post_import_sync(guild_id).await.unwrap()
        else {
            panic!("expected Ready lease for newly claimed guild");
        };
        assert!(
            db.list_pending_post_import_follow_ups()
                .await
                .unwrap()
                .iter()
                .any(|(id, _)| *id == guild_id),
            "follow_up_due_at must stay non-null while reconciliation is in flight"
        );

        // 3. A second import arrives WHILE run 1 is in flight -> deferred inside cooldown
        //    and advances follow_up_due_at past token_1.
        let deferred = db.claim_post_import_sync(guild_id, cooldown).await.unwrap();
        assert!(matches!(deferred, PostImportSyncClaim::Deferred { .. }));

        // 4. Run 1 finishes and tries to clear token_1 -> MUST NOT clear run 2's newer marker!
        assert!(
            !db.complete_post_import_sync(guild_id, token_1)
                .await
                .unwrap(),
            "completing run 1 must preserve a newer follow_up_due_at written mid-run"
        );
        assert!(matches!(
            db.begin_due_post_import_sync(guild_id).await.unwrap(),
            FollowUpLease::NotYetDue(_)
        ));

        // 5. After cooldown elapses, run 2 leases the due follow-up and completes it cleanly.
        tokio::time::sleep(std::time::Duration::from_millis(320)).await;
        let FollowUpLease::Ready { due_token: token_2 } =
            db.begin_due_post_import_sync(guild_id).await.unwrap()
        else {
            panic!("expected Ready lease once cooldown elapsed");
        };
        assert!(
            db.complete_post_import_sync(guild_id, token_2)
                .await
                .unwrap(),
            "completing run 2 with no newer import must clear follow_up_due_at"
        );
        assert_eq!(
            db.begin_due_post_import_sync(guild_id).await.unwrap(),
            FollowUpLease::NonePending
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn apply_role_sync_rejects_a_role_from_another_group() {
        let db = test_db().await;
        let (group_a, _owner_a, _role_a, _guild_a) = guild_group_with_synced_role(&db).await;
        let (_group_b, _owner_b, role_b, _guild_b) = guild_group_with_synced_role(&db).await;
        let user = next_id();

        let result = db
            .apply_role_sync(
                group_a.id,
                vec![RoleSyncPlan {
                    role_id: role_b.id,
                    adds: vec![(user, "X".to_string())],
                    removes: vec![],
                }],
            )
            .await;

        assert!(matches!(
            result.unwrap_err().downcast_ref::<GroupError>(),
            Some(GroupError::RoleNotFound)
        ));
        assert!(!is_role_member(&db, role_b.id, user).await);
        assert!(!is_group_member(&db, group_a.id, user).await);
        assert!(!is_group_member(&db, _group_b.id, user).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn sync_removal_hands_over_members_who_hold_a_manual_role() {
        let db = test_db().await;
        let (group, owner, synced_role, _guild) = guild_group_with_synced_role(&db).await;
        let u = next_id();
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: synced_role.id,
                adds: vec![(u, "U".to_string())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();
        assert_eq!(
            member_source(&db, group.id, u).await,
            Some(GroupMemberSource::Synced as i16)
        );

        let manual_role = db
            .create_group_role(group.id, owner.id, "Manual role".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, manual_role.id, u)
            .await
            .unwrap();
        assert_eq!(
            member_source(&db, group.id, u).await,
            Some(GroupMemberSource::Synced as i16),
            "the invariant helper never downgrades or upgrades an existing member"
        );

        let summary = db
            .apply_role_sync(
                group.id,
                vec![RoleSyncPlan {
                    role_id: synced_role.id,
                    adds: vec![],
                    removes: vec![u],
                }],
            )
            .await
            .unwrap();

        assert_eq!(summary.handed_over, 1);
        assert_eq!(summary.left_group, 0);
        assert!(is_group_member(&db, group.id, u).await);
        assert!(is_role_member(&db, manual_role.id, u).await);
        assert!(!is_role_member(&db, synced_role.id, u).await);
        assert_eq!(
            member_source(&db, group.id, u).await,
            Some(GroupMemberSource::Manual as i16)
        );

        db.remove_group_member(group.id, owner.id, u).await.unwrap();
        assert!(!is_role_member(&db, manual_role.id, u).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn re_adding_a_synced_member_by_hand_promotes_them_to_manual() {
        let db = test_db().await;
        let (group, owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let u = next_id();
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![(u, "U".to_string())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();
        assert_eq!(
            member_source(&db, group.id, u).await,
            Some(GroupMemberSource::Synced as i16)
        );

        db.add_group_member(group.id, owner.id, u, None)
            .await
            .unwrap();

        assert_eq!(
            member_source(&db, group.id, u).await,
            Some(GroupMemberSource::Manual as i16)
        );
        assert!(is_group_member(&db, group.id, u).await);
        assert!(db.remove_group_member(group.id, owner.id, u).await.is_ok());
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn sync_removal_drops_synced_members_but_keeps_manual_ones() {
        let db = test_db().await;
        let (group, owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let synced = next_id();
        let manual = fresh_user(&db, "manual").await;
        db.add_group_member(group.id, owner.id, manual.id, None)
            .await
            .unwrap();
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![
                    (synced, "Synced".to_string()),
                    (manual.id, "Manual".to_string()),
                ],
                removes: vec![],
            }],
        )
        .await
        .unwrap();
        assert!(is_role_member(&db, role.id, manual.id).await);
        assert_eq!(
            member_source(&db, group.id, manual.id).await,
            Some(GroupMemberSource::Manual as i16),
            "sync never downgrades a manual member"
        );

        let summary = db
            .apply_role_sync(
                group.id,
                vec![RoleSyncPlan {
                    role_id: role.id,
                    adds: vec![],
                    removes: vec![synced, manual.id],
                }],
            )
            .await
            .unwrap();

        assert_eq!(summary.removed, 2);
        assert_eq!(summary.left_group, 1);
        assert!(!is_role_member(&db, role.id, synced).await);
        assert!(!is_group_member(&db, group.id, synced).await);
        assert!(!is_role_member(&db, role.id, manual.id).await);
        assert!(is_group_member(&db, group.id, manual.id).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn a_synced_member_in_two_roles_stays_until_the_last_role_goes() {
        let db = test_db().await;
        let (group, owner, role_a, _guild) = guild_group_with_synced_role(&db).await;
        let role_b = db
            .import_discord_role(group.id, owner.id, next_id(), "Healers".to_string(), 2)
            .await
            .unwrap();
        let user = next_id();
        db.apply_role_sync(
            group.id,
            vec![
                RoleSyncPlan {
                    role_id: role_a.id,
                    adds: vec![(user, "U".to_string())],
                    removes: vec![],
                },
                RoleSyncPlan {
                    role_id: role_b.id,
                    adds: vec![(user, "U".to_string())],
                    removes: vec![],
                },
            ],
        )
        .await
        .unwrap();

        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role_a.id,
                adds: vec![],
                removes: vec![user],
            }],
        )
        .await
        .unwrap();
        assert!(
            is_group_member(&db, group.id, user).await,
            "still holds role_b"
        );

        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role_b.id,
                adds: vec![],
                removes: vec![user],
            }],
        )
        .await
        .unwrap();
        assert!(!is_group_member(&db, group.id, user).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn guild_lookups_see_only_synced_roles() {
        let db = test_db().await;
        let (group, owner, role, guild_id) = guild_group_with_synced_role(&db).await;
        db.create_group_role(group.id, owner.id, "Manual".to_string())
            .await
            .unwrap();

        assert!(db.guild_has_synced_roles(guild_id).await.unwrap());
        assert!(!db.guild_has_synced_roles(next_id()).await.unwrap());
        let synced = db.synced_roles_for_guild(guild_id).await.unwrap();
        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].role_id, role.id);
        assert_eq!(synced[0].discord_role_id, role.discord_role_id.unwrap());
        assert!(
            db.guilds_with_discord_roles()
                .await
                .unwrap()
                .contains(&guild_id)
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn orphaning_a_role_keeps_its_members() {
        let db = test_db().await;
        let (group, _owner, role, guild_id) = guild_group_with_synced_role(&db).await;
        let user = next_id();
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![(user, "U".to_string())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();

        db.mark_role_orphaned(guild_id, role.discord_role_id.unwrap())
            .await
            .unwrap();

        let reloaded = group_role::Entity::find_by_id(role.id)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.sync_state, GroupRoleSyncState::Orphaned as i16);
        assert!(is_role_member(&db, role.id, user).await);
        assert!(
            db.synced_roles_for_guild(guild_id)
                .await
                .unwrap()
                .is_empty(),
            "an orphaned role no longer takes membership from gateway events"
        );
        // ...but the guild is still walked, and the role is still offered to
        // the walk, because orphaning has to be reversible: it is one bad
        // roles listing away and nothing else ever writes `Synced` back.
        assert!(
            db.guilds_with_discord_roles()
                .await
                .unwrap()
                .contains(&guild_id)
        );
        let backed = db.discord_roles_for_guild(guild_id).await.unwrap();
        let orphan = backed
            .iter()
            .find(|entry| entry.role.role_id == role.id)
            .expect("the orphaned role is still listed for reconciliation");
        assert!(orphan.orphaned);

        assert_eq!(
            db.restore_roles(vec![role.id]).await.unwrap(),
            1,
            "seeing the Discord role again puts it back into service"
        );
        assert_eq!(
            db.synced_roles_for_guild(guild_id).await.unwrap().len(),
            1,
            "and it syncs again"
        );
        assert!(
            is_role_member(&db, role.id, user).await,
            "without disturbing its members"
        );
        assert_eq!(
            db.restore_roles(vec![role.id]).await.unwrap(),
            0,
            "restoring an already-synced role changes nothing"
        );
    }

    /// A stale reconcile must not undo a gateway event that landed while its
    /// snapshot was being fetched. The persisted revision changes on the
    /// event, invalidating every part of the older plan.
    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn a_snapshot_older_than_the_membership_does_not_remove_it() {
        let db = test_db().await;
        let (group, _owner, role, _guild_id) = guild_group_with_synced_role(&db).await;
        let user = next_id();

        // T0: the reconcile starts reading Discord, where this user has no
        // role yet.
        let snapshot_revision = db.group_sync_revision(group.id).await.unwrap();

        // T1: a gateway event grants them the role.
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![(user, "U".to_string())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();

        // T2: the stale plan lands. They are in `current` and not in
        // `desired`, so it wants them gone.
        let summary = db
            .apply_role_sync_from_snapshot(
                group.id,
                vec![RoleSyncPlan {
                    role_id: role.id,
                    adds: vec![],
                    removes: vec![user],
                }],
                snapshot_revision,
            )
            .await
            .unwrap();

        assert!(summary.discarded);
        assert_eq!(summary.removed, 0, "the newer membership outranks the plan");
        assert_eq!(summary.left_group, 0);
        assert!(is_role_member(&db, role.id, user).await);
        assert!(is_group_member(&db, group.id, user).await);

        // A snapshot taken *after* the membership removes it as normal, so
        // this defers to newer writes rather than disabling removal.
        let later = db
            .apply_role_sync_from_snapshot(
                group.id,
                vec![RoleSyncPlan {
                    role_id: role.id,
                    adds: vec![],
                    removes: vec![user],
                }],
                db.group_sync_revision(group.id).await.unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(later.removed, 1);
        assert!(!is_group_member(&db, group.id, user).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn stale_snapshot_cannot_restore_a_removed_or_already_absent_member() {
        let db = test_db().await;
        let (group, _owner, role, _guild) = guild_group_with_synced_role(&db).await;
        let user = next_id();
        for initially_present in [true, false] {
            if initially_present {
                db.apply_role_sync(
                    group.id,
                    vec![RoleSyncPlan {
                        role_id: role.id,
                        adds: vec![(user, "Member".into())],
                        removes: vec![],
                    }],
                )
                .await
                .unwrap();
            }
            let revision = db.group_sync_revision(group.id).await.unwrap();
            db.apply_role_sync(
                group.id,
                vec![RoleSyncPlan {
                    role_id: role.id,
                    adds: vec![],
                    removes: vec![user],
                }],
            )
            .await
            .unwrap();
            let summary = db
                .apply_role_sync_from_snapshot(
                    group.id,
                    vec![RoleSyncPlan {
                        role_id: role.id,
                        adds: vec![(user, "Member".into())],
                        removes: vec![],
                    }],
                    revision,
                )
                .await
                .unwrap();
            assert!(summary.discarded);
            assert_eq!(summary.added, 0);
            assert!(!is_role_member(&db, role.id, user).await);
            assert!(!is_group_member(&db, group.id, user).await);
        }
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn freezing_rejects_pending_snapshot_and_gateway_changes() {
        let db = test_db().await;
        let (group, _owner, role, guild) = guild_group_with_synced_role(&db).await;
        let user = next_id();
        let newcomer = next_id();
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![(user, "Member".into())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();
        let revision = db.group_sync_revision(group.id).await.unwrap();
        db.freeze_group_for_guild(guild, "Removed".into())
            .await
            .unwrap();
        let plan = RoleSyncPlan {
            role_id: role.id,
            adds: vec![(newcomer, "Late".into())],
            removes: vec![user],
        };
        let rejected = db
            .apply_role_sync_from_snapshot(group.id, vec![plan.clone()], revision)
            .await
            .unwrap();
        assert!(rejected.discarded);
        db.apply_role_sync(group.id, vec![plan]).await.unwrap();
        assert!(is_role_member(&db, role.id, user).await);
        assert!(is_group_member(&db, group.id, user).await);
        assert!(!is_role_member(&db, role.id, newcomer).await);
        assert!(!is_group_member(&db, group.id, newcomer).await);
        assert_eq!(db.restore_roles(vec![role.id]).await.unwrap(), 0);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn manual_role_accepts_unknown_discord_user_after_authorization() {
        let db = test_db().await;
        let (group, owner, synced, _guild) = guild_group_with_synced_role(&db).await;
        let role = db
            .create_group_role(group.id, owner.id, "Manual".into())
            .await
            .unwrap();
        let user = next_id();
        assert!(
            db.add_group_role_member_with_name(
                group.id,
                owner.id + 1,
                role.id,
                user,
                Some("New".into())
            )
            .await
            .is_err()
        );
        assert!(
            db.add_group_role_member_with_name(
                group.id,
                owner.id,
                synced.id,
                user,
                Some("New".into())
            )
            .await
            .is_err()
        );
        assert!(
            discord_user::Entity::find_by_id(user)
                .one(&db.db)
                .await
                .unwrap()
                .is_none()
        );
        db.add_group_role_member_with_name(group.id, owner.id, role.id, user, Some("New".into()))
            .await
            .unwrap();
        assert!(is_role_member(&db, role.id, user).await);
        assert!(is_group_member(&db, group.id, user).await);
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn freezing_unlinks_the_guild_and_keeps_everyone() {
        let db = test_db().await;
        let (group, owner, role, guild_id) = guild_group_with_synced_role(&db).await;
        let user = next_id();
        db.apply_role_sync(
            group.id,
            vec![RoleSyncPlan {
                role_id: role.id,
                adds: vec![(user, "U".to_string())],
                removes: vec![],
            }],
        )
        .await
        .unwrap();

        let frozen = db
            .freeze_group_for_guild(
                guild_id,
                "The Ultros bot was removed from the server".to_string(),
            )
            .await
            .unwrap();
        assert_eq!(frozen, Some(group.id));

        let reloaded = user_group::Entity::find_by_id(group.id)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.guild_id, None);
        assert_eq!(reloaded.source, GroupSource::Manual as i16);
        assert!(reloaded.frozen_reason.is_some());
        assert!(is_group_member(&db, group.id, user).await);
        assert!(is_group_member(&db, group.id, owner.id).await);
        let role = group_role::Entity::find_by_id(role.id)
            .one(&db.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(role.source, GroupRoleSource::Manual as i16);
        assert_eq!(role.sync_state, GroupRoleSyncState::Orphaned as i16);
        assert_eq!(
            member_source(&db, group.id, user).await,
            Some(GroupMemberSource::Manual as i16),
            "a frozen group has no Discord link left to sync from"
        );
        db.remove_group_member(group.id, owner.id, user)
            .await
            .unwrap();
        assert!(!is_group_member(&db, group.id, user).await);

        // The guild slot is free again: a new group can be linked to it.
        db.create_group_from_guild("Relinked".to_string(), owner.id, guild_id, None)
            .await
            .unwrap();
        assert_eq!(
            db.freeze_group_for_guild(next_id(), "x".to_string())
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn group_detail_bundles_roles_and_member_count() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Officers".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();

        let (detail_group, roles, member_count, membership) = db
            .get_group_detail_with_membership(group.id, member.id)
            .await
            .unwrap();
        assert_eq!(membership, Some(GroupMemberSource::Manual));
        assert_eq!(
            db.get_group_detail_with_membership(group.id, owner.id)
                .await
                .unwrap()
                .3,
            None
        );
        assert_eq!(detail_group.id, group.id);
        assert_eq!(roles.len(), 1);
        assert_eq!(roles[0].1, 1);
        assert_eq!(member_count, 2, "owner plus one member");

        let counts = db.group_member_counts(&[group.id]).await.unwrap();
        assert_eq!(counts.get(&group.id), Some(&2));
        assert!(db.group_member_counts(&[]).await.unwrap().is_empty());
    }

    /// The groups grid renders straight off this list, so the counts have to
    /// match what `get_group_detail` would have reported per card — including
    /// the zero for a group with no roles at all, which the aggregate returns
    /// no row for.
    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn group_summaries_carry_member_and_role_counts() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let roleless = db
            .create_group("Roleless group".to_string(), owner.id)
            .await
            .unwrap();
        let member = fresh_user(&db, "member").await;
        let role = db
            .create_group_role(group.id, owner.id, "Officers".to_string())
            .await
            .unwrap();
        db.add_group_role_member(group.id, owner.id, role.id, member.id)
            .await
            .unwrap();
        db.create_group_role(group.id, owner.id, "Crafters".to_string())
            .await
            .unwrap();

        let summaries = db.get_group_summaries_for_user(owner.id).await.unwrap();
        let counted = summaries
            .iter()
            .find(|UserGroupSummaryReturn(g, ..)| g.id == group.id)
            .expect("the owner's group is listed");
        assert_eq!(counted.1, 2, "owner plus one member");
        assert_eq!(counted.2, 2);

        // No `group_role` rows at all, so that aggregate returns nothing for
        // this group and the card has to fall back to zero rather than drop it.
        let bare = summaries
            .iter()
            .find(|UserGroupSummaryReturn(g, ..)| g.id == roleless.id)
            .expect("a group with no roles is still listed");
        assert_eq!(
            (bare.1, bare.2),
            (1, 0),
            "the owner is a member of their own group"
        );

        assert!(db.group_role_counts(&[]).await.unwrap().is_empty());
    }

    /// A `%` typed into the member-search box has to match a literal `%`. Left
    /// unescaped it is a wildcard, so a single character would return the
    /// whole `discord_user` table to whoever owns any group.
    #[test]
    fn like_wildcards_typed_by_a_user_are_escaped() {
        assert_eq!(escape_like("bob"), "bob");
        assert_eq!(escape_like("50%"), "50\\%");
        assert_eq!(escape_like("a_b"), "a\\_b");
        // The backslash is escaped first, or escaping the wildcards would
        // themselves be undone by a backslash the user typed.
        assert_eq!(escape_like("a\\%"), "a\\\\\\%");
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn member_search_is_owner_only_and_matches_a_case_insensitive_prefix() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let stranger = fresh_user(&db, "stranger").await;
        let id = next_id();
        let target = db
            .get_or_create_discord_user(id as u64, format!("Zaraband-{id}"))
            .await
            .unwrap();

        let hits = db
            .search_group_member_candidates(group.id, owner.id, "zara")
            .await
            .unwrap();
        assert!(
            hits.iter().any(|u| u.id == target.id),
            "a lowercase prefix must match a capitalised username"
        );

        assert!(
            db.search_group_member_candidates(group.id, owner.id, "   ")
                .await
                .unwrap()
                .is_empty(),
            "a blank query is an empty result, not every user"
        );

        assert!(
            db.search_group_member_candidates(group.id, stranger.id, "zara")
                .await
                .is_err(),
            "only the group owner may search for candidates"
        );
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn member_search_never_returns_more_than_the_cap() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let prefix = format!("capped{}", next_id());
        for index in 0..(MEMBER_SEARCH_LIMIT + 5) {
            let id = next_id();
            db.get_or_create_discord_user(id as u64, format!("{prefix}-{index}"))
                .await
                .unwrap();
        }

        let hits = db
            .search_group_member_candidates(group.id, owner.id, &prefix)
            .await
            .unwrap();
        assert_eq!(hits.len() as u64, MEMBER_SEARCH_LIMIT);
    }

    /// Drives the "not on Ultros yet" hint on Discord-backed search, so a
    /// missing id has to come back missing rather than defaulting to present.
    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn discord_users_present_reports_only_ids_with_a_row() {
        let db = test_db().await;
        let known = fresh_user(&db, "known").await;
        let unknown = next_id();

        let present = db
            .discord_users_present(&[known.id, unknown])
            .await
            .unwrap();
        assert!(present.contains(&known.id));
        assert!(!present.contains(&unknown));
        assert!(db.discord_users_present(&[]).await.unwrap().is_empty());
    }

    #[tokio::test]
    #[ignore = "requires live DB"]
    async fn get_owned_group_refuses_a_non_owner() {
        let db = test_db().await;
        let (group, owner) = group_with_owner(&db).await;
        let member = fresh_user(&db, "member").await;
        db.add_group_member(group.id, owner.id, member.id, None)
            .await
            .unwrap();

        assert_eq!(
            db.get_owned_group(group.id, owner.id).await.unwrap().id,
            group.id
        );
        // Membership is not ownership: the Discord-facing endpoints hang off
        // this check, and a member must not be able to reach the guild.
        assert!(db.get_owned_group(group.id, member.id).await.is_err());
    }
}
