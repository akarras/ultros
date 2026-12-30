pub use sea_orm_migration::prelude::*;
#[cfg(test)]
mod listing_index_tests;
mod m20260910_000001_guest_list_adoption;
mod m20260912_000001_active_listing_id_seq_negative_range;
mod m20260915_000001_alert_event_inbox;
mod m20260922_000001_alert_market_triggers;
mod m20260923_000001_active_listing_id_bigint;
mod m20260923_000002_sale_history_id_seq_wrap;
mod m20261018_000001_retainer_name_prefix;
mod m20261023_000001_listing_board_revisions;
mod m20261023_000002_recent_sale_history;
mod online_index;

mod m20220101_000001_create_table;
mod m20220908_111724_create_index;
mod m20220908_170456_add_world_id_to_sale;
mod m20220911_182657_add_character_verification_tables;
mod m20220911_200503_add_sale_index;
mod m20220912_194248_joint_foreign_key_world_retainer;
mod m20220912_201555_drop_retainer_universalis_id;
mod m20220912_202909_drop_old_listing_retainer_fk;
mod m20220913_102706_retainer_id_before_world_id_in_foreign_key;
mod m20220916_011325_drop_retainer_id_from_retainer_undercut;
mod m20220918_135945_add_item_id_and_retainer_indexes;
mod m20220918_203336_add_retainer_index_to_active_listing;
mod m20221003_151617_add_time_index;
mod m20221015_143611_sale_history_index;
mod m20221031_185333_add_order_column;
mod m20221112_211028_add_final_fantasy_character_relation_to_verification;
mod m20221227_164853_price_alert;
mod m20230311_230232_cleanup_fks;
mod m20230312_184157_add_last_updated_table;
mod m20230918_033709_remove_junk_pk_from_listing;
mod m20240203_230653_add_list_item_owned_quantity;
mod m20240424_000001_create_notification_endpoints;
mod m20240520_000001_shared_lists;
mod m20260510_000001_price_alert_phase1;
mod m20260512_000001_push_subscription;
mod m20260513_000001_list_item_target_price;
mod m20260513_000002_alert_list_threshold;
mod m20260514_000001_notification_endpoint_created_at_tz;
mod m20260514_000002_alert_list_update;
mod m20260514_000003_list_activity;
mod m20260802_000001_authless_character_claims;
mod m20260802_000002_user_group_discord_guild;
mod m20260804_000001_active_listing_cheapest_index;
mod m20260805_000001_group_invite;
mod m20260808_000001_active_listing_identity_columns;
mod m20260809_000001_notification_endpoint_health;
mod m20260811_000001_drop_unused_sale_history_full_index;
mod m20260828_000001_active_listing_world_index;
mod m20260905_000001_list_item_acquired_integer;
mod m20260907_000001_alert_retainer_sale;
mod m20260907_000001_group_roles;
mod m20260907_000001_list_doc;
mod m20260908_000001_group_role_member_added_at;
mod m20260908_000002_group_sync_revision;
mod m20260908_000003_market_sweep;

mod m20261020_000001_listing_board_reviews;

pub struct Migrator;
mod m20261018_000001_plugin_devices;
mod m20261018_000002_plugin_retainer_links;
mod m20261018_000003_plugin_pairing_links;
mod m20261018_000004_game_retainer_listings;
mod m20261027_000001_retainer_preferences;
mod m20261120_000001_clickhouse_sale_outbox;
mod m20261121_000001_auth_revocations;
mod m20261123_000001_guild_post_import_sync_claim;
mod m20261129_000001_plugin_gil_tracking;
mod m20261214_000001_drop_unused_active_listing_indexes;
mod m20261214_000002_notification_event_id_indexes;
mod m20261214_000003_native_sale_outbox;
mod m20261214_000004_native_market_outbox;
mod m20261216_000001_topcoat_rollout;
mod m20261225_000001_sale_retention;
mod m20261226_000001_drop_listing_last_updated_time_index;
mod m20261226_000002_gil_sale_details;
mod m20261227_000001_fewer_sale_reads;
mod m20261229_000001_plugin_reconnect;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20220101_000001_create_table::Migration),
            Box::new(m20220908_111724_create_index::Migration),
            Box::new(m20220908_170456_add_world_id_to_sale::Migration),
            Box::new(m20220911_182657_add_character_verification_tables::Migration),
            Box::new(m20220911_200503_add_sale_index::Migration),
            Box::new(m20220912_194248_joint_foreign_key_world_retainer::Migration),
            Box::new(m20220912_201555_drop_retainer_universalis_id::Migration),
            Box::new(m20220912_202909_drop_old_listing_retainer_fk::Migration),
            Box::new(m20220913_102706_retainer_id_before_world_id_in_foreign_key::Migration),
            Box::new(m20220916_011325_drop_retainer_id_from_retainer_undercut::Migration),
            Box::new(m20220918_135945_add_item_id_and_retainer_indexes::Migration),
            Box::new(m20220918_203336_add_retainer_index_to_active_listing::Migration),
            Box::new(m20221003_151617_add_time_index::Migration),
            Box::new(m20221015_143611_sale_history_index::Migration),
            Box::new(m20221031_185333_add_order_column::Migration),
            Box::new(
                m20221112_211028_add_final_fantasy_character_relation_to_verification::Migration,
            ),
            Box::new(m20221227_164853_price_alert::Migration),
            Box::new(m20230311_230232_cleanup_fks::Migration),
            Box::new(m20230312_184157_add_last_updated_table::Migration),
            Box::new(m20230918_033709_remove_junk_pk_from_listing::Migration),
            Box::new(m20240203_230653_add_list_item_owned_quantity::Migration),
            Box::new(m20240424_000001_create_notification_endpoints::Migration),
            Box::new(m20240520_000001_shared_lists::Migration),
            Box::new(m20260510_000001_price_alert_phase1::Migration),
            Box::new(m20260512_000001_push_subscription::Migration),
            Box::new(m20260513_000001_list_item_target_price::Migration),
            Box::new(m20260513_000002_alert_list_threshold::Migration),
            Box::new(m20260514_000001_notification_endpoint_created_at_tz::Migration),
            Box::new(m20260514_000002_alert_list_update::Migration),
            Box::new(m20260514_000003_list_activity::Migration),
            Box::new(m20260802_000001_authless_character_claims::Migration),
            Box::new(m20260802_000002_user_group_discord_guild::Migration),
            Box::new(m20260804_000001_active_listing_cheapest_index::Migration),
            Box::new(m20260805_000001_group_invite::Migration),
            Box::new(m20260808_000001_active_listing_identity_columns::Migration),
            Box::new(m20260809_000001_notification_endpoint_health::Migration),
            Box::new(m20260811_000001_drop_unused_sale_history_full_index::Migration),
            Box::new(m20260828_000001_active_listing_world_index::Migration),
            Box::new(m20260905_000001_list_item_acquired_integer::Migration),
            Box::new(m20260907_000001_group_roles::Migration),
            Box::new(m20260907_000001_alert_retainer_sale::Migration),
            Box::new(m20260908_000001_group_role_member_added_at::Migration),
            Box::new(m20260908_000002_group_sync_revision::Migration),
            Box::new(m20260907_000001_list_doc::Migration),
            Box::new(m20260908_000003_market_sweep::Migration),
            Box::new(m20260910_000001_guest_list_adoption::Migration),
            Box::new(m20260912_000001_active_listing_id_seq_negative_range::Migration),
            Box::new(m20260915_000001_alert_event_inbox::Migration),
            Box::new(m20260922_000001_alert_market_triggers::Migration),
            Box::new(m20260923_000001_active_listing_id_bigint::Migration),
            Box::new(m20260923_000002_sale_history_id_seq_wrap::Migration),
            Box::new(m20261018_000001_retainer_name_prefix::Migration),
            Box::new(m20261018_000001_plugin_devices::Migration),
            Box::new(m20261018_000002_plugin_retainer_links::Migration),
            Box::new(m20261018_000003_plugin_pairing_links::Migration),
            Box::new(m20261018_000004_game_retainer_listings::Migration),
            Box::new(m20261020_000001_listing_board_reviews::Migration),
            Box::new(m20261023_000001_listing_board_revisions::Migration),
            Box::new(m20261023_000002_recent_sale_history::Migration),
            Box::new(m20261027_000001_retainer_preferences::Migration),
            Box::new(m20261120_000001_clickhouse_sale_outbox::Migration),
            Box::new(m20261121_000001_auth_revocations::Migration),
            Box::new(m20261123_000001_guild_post_import_sync_claim::Migration),
            Box::new(m20261129_000001_plugin_gil_tracking::Migration),
            Box::new(m20261214_000001_drop_unused_active_listing_indexes::Migration),
            Box::new(m20261214_000002_notification_event_id_indexes::Migration),
            Box::new(m20261214_000003_native_sale_outbox::Migration),
            Box::new(m20261214_000004_native_market_outbox::Migration),
            Box::new(m20261216_000001_topcoat_rollout::Migration),
            Box::new(m20261225_000001_sale_retention::Migration),
            Box::new(m20261226_000001_drop_listing_last_updated_time_index::Migration),
            Box::new(m20261226_000002_gil_sale_details::Migration),
            Box::new(m20261227_000001_fewer_sale_reads::Migration),
            Box::new(m20261229_000001_plugin_reconnect::Migration),
        ]
    }
}
