use crate::UltrosDb;
use sea_orm::{DbBackend, FromQueryResult, Statement};
use universalis::{ItemId, WorldId};

/// A single committed view of each requested board, including empty ones.
/// Universalis uses zero for the floor of a quality with no listings.
#[derive(Debug, FromQueryResult, Default, PartialEq, Eq)]
pub struct BoardSummary {
    pub world_id: i32,
    pub item_id: i32,
    pub listings_count: i64,
    pub units_for_sale: i64,
    pub min_price: i32,
    pub min_price_nq: i32,
    pub min_price_hq: i32,
    pub last_sale: Option<chrono::NaiveDateTime>,
}

impl UltrosDb {
    /// One read-only statement per batch. Keep the lookup keys paired across
    /// worlds and use the sale history index rather than joining every sale
    /// to every listing. No board locks or freshness markers are needed.
    pub async fn market_board_summaries(
        &self,
        boards: &[(WorldId, ItemId)],
    ) -> anyhow::Result<Vec<BoardSummary>> {
        if boards.is_empty() {
            return Ok(Vec::new());
        }
        let mut bindings = Vec::with_capacity(boards.len() * 2);
        let tuples = boards
            .iter()
            .enumerate()
            .map(|(i, (world, item))| {
                bindings.extend([world.0.into(), item.0.into()]);
                format!("(${}::int, ${}::int)", i * 2 + 1, i * 2 + 2)
            })
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT b.world_id, b.item_id, l.*,
                    (SELECT sold_date FROM sale_history
                     WHERE world_id = b.world_id AND sold_item_id = b.item_id
                     ORDER BY sold_date DESC LIMIT 1) AS last_sale
             FROM (VALUES {tuples}) AS b(world_id, item_id)
             CROSS JOIN LATERAL (
                 SELECT count(*) AS listings_count, coalesce(sum(quantity), 0) AS units_for_sale,
                        coalesce(min(price_per_unit), 0) AS min_price,
                        coalesce(min(price_per_unit) FILTER (WHERE NOT hq), 0) AS min_price_nq,
                        coalesce(min(price_per_unit) FILTER (WHERE hq), 0) AS min_price_hq
                 FROM active_listing WHERE world_id = b.world_id AND item_id = b.item_id
             ) l"
        );
        let _budget = self.ingest_budget.acquire().await?;
        Ok(
            BoardSummary::find_by_statement(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                bindings,
            ))
            .all(&self.db)
            .await?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_db::{connect, listing, seed_market};
    use sea_orm::ConnectionTrait;

    #[tokio::test]
    #[ignore = "requires ULTROS_PLUGIN_TEST_DATABASE_URL pointing at a disposable loopback database"]
    async fn observation_reads_exact_boards_without_creating_markers_postgres() {
        let db = connect().await;
        seed_market(&db).await;
        let world = WorldId(30001);
        let item = ItemId(9001);
        let mut hq = listing("B", 120);
        hq.hq = true;
        hq.quantity = Some(5);
        db.add_listings(vec![listing("A", 150), hq], item, world)
            .await
            .unwrap();
        db.get_connection().execute_unprepared(
            "DELETE FROM sale_history WHERE world_id=30001 AND sold_item_id=9001;
             INSERT INTO unknown_final_fantasy_character(id,name) VALUES(30001,'Observer') ON CONFLICT DO NOTHING;
             INSERT INTO sale_history(world_id,sold_item_id,quantity,price_per_item,buying_character_id,hq,sold_date)
             VALUES(30001,9001,1,120,30001,true,'2026-12-15 01:02:03'),
                   (30001,9001,1,150,30001,false,'2026-12-14 01:02:03');"
        ).await.unwrap();
        let marker = db
            .get_listing_last_updated_for_worlds(item, &[world.0])
            .await
            .unwrap();
        let mut rows = db
            .market_board_summaries(&[(world, item), (world, ItemId(9002)), (WorldId(30002), item)])
            .await
            .unwrap();
        rows.sort_by_key(|r| (r.world_id, r.item_id));
        assert_eq!(
            rows,
            [
                BoardSummary {
                    world_id: 30001,
                    item_id: 9001,
                    listings_count: 2,
                    units_for_sale: 6,
                    min_price: 120,
                    min_price_nq: 150,
                    min_price_hq: 120,
                    last_sale: Some("2026-12-15T01:02:03".parse().unwrap()),
                },
                BoardSummary {
                    world_id: 30001,
                    item_id: 9002,
                    ..Default::default()
                },
                BoardSummary {
                    world_id: 30002,
                    item_id: 9001,
                    ..Default::default()
                },
            ]
        );
        assert_eq!(
            db.get_listing_last_updated_for_worlds(item, &[world.0])
                .await
                .unwrap(),
            marker
        );
        assert!(
            db.get_listing_last_updated_for_worlds(ItemId(9002), &[world.0])
                .await
                .unwrap()
                .is_empty()
        );
    }
}
