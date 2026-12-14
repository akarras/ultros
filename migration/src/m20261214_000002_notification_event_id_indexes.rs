use crate::online_index::OnlineIndex;
use sea_orm_migration::prelude::*;

/// Full btrees support both refresh_notification_pending() and the
/// alert_event ON DELETE CASCADE checks, including completed deliveries.
#[derive(DeriveMigrationName)]
pub struct Migration;

const OUTBOX: OnlineIndex = OnlineIndex {
    name: "idx_notification_outbox_event_id",
    table: "notification_outbox",
    column: "event_id",
    unique: false,
};
const DELIVERY: OnlineIndex = OnlineIndex {
    name: "idx_plugin_delivery_event_id",
    table: "plugin_delivery",
    column: "event_id",
    unique: false,
};

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(false)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        OUTBOX.create(manager).await?;
        DELIVERY.create(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        DELIVERY.drop_index(manager).await?;
        OUTBOX.drop_index(manager).await
    }
}
