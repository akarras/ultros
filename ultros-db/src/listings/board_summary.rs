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

/// A purchase route and the two selling prices shown in Flip Finder.
/// The player's estimate can differ from the price used for scoring.
#[derive(Debug, Clone, Copy)]
pub struct FlipOffer {
    pub item_id: i32,
    pub hq: bool,
    pub world_id: i32,
    pub list_price: i32,
    pub capped_price: i32,
}

/// One quality on a specific route. The cheapest stack breaks price ties
/// by quantity so its total is the smallest outlay at that unit price.
#[derive(Debug, FromQueryResult, serde::Serialize)]
pub struct FlipQuote {
    pub item_id: i32,
    pub hq: bool,
    pub world_id: i32,
    pub price: Option<i32>,
    pub quantity: Option<i32>,
    pub age_seconds: Option<i64>,
    pub home_floor: Option<i32>,
    /// Same-quality stacks on the selling world, at any price.
    pub home_listings: i64,
    /// Stacks at or below the player's "List at" price.
    pub at_list: i64,
    /// Stacks at or below the capped price used for the score.
    pub competing: i64,
}

impl UltrosDb {
    /// Read both sides in the same statement, including empty boards. Keep
    /// both price comparisons and the total on the very same set of stacks.
    pub async fn flip_quotes(
        &self,
        home: i32,
        offers: &[FlipOffer],
    ) -> anyhow::Result<Vec<FlipQuote>> {
        let mut quotes = Vec::with_capacity(offers.len());
        for batch in offers.chunks(512) {
            let mut bindings = vec![home.into()];
            let tuples = batch
                .iter()
                .map(|offer| {
                    let n = bindings.len() + 1;
                    bindings.extend([
                        offer.item_id.into(),
                        offer.hq.into(),
                        offer.world_id.into(),
                        offer.list_price.into(),
                        offer.capped_price.into(),
                    ]);
                    format!(
                        "(${n}::int, ${}::boolean, ${}::int, ${}::int, ${}::int)",
                        n + 1,
                        n + 2,
                        n + 3,
                        n + 4
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT o.item_id, o.hq, o.world_id, buy.price, buy.quantity,
                        EXTRACT(EPOCH FROM (now() AT TIME ZONE 'UTC' - u.date_time))::bigint AS age_seconds,
                        sell.home_floor, sell.home_listings, sell.at_list, sell.competing
                 FROM (VALUES {tuples}) AS o(item_id, hq, world_id, list_price, capped_price)
                 LEFT JOIN listing_last_updated u USING (world_id, item_id)
                 LEFT JOIN LATERAL (
                    SELECT price_per_unit AS price, quantity FROM active_listing
                    WHERE world_id=o.world_id AND item_id=o.item_id AND hq=o.hq
                      AND price_per_unit>0 AND quantity>0
                    ORDER BY price_per_unit, quantity LIMIT 1
                 ) buy ON true
                 CROSS JOIN LATERAL (
                    SELECT min(price_per_unit) AS home_floor,
                           count(*) AS home_listings,
                           count(*) FILTER (WHERE price_per_unit<=o.list_price) AS at_list,
                           count(*) FILTER (WHERE price_per_unit<=o.capped_price) AS competing
                    FROM active_listing
                    WHERE world_id=$1 AND item_id=o.item_id AND hq=o.hq
                      AND price_per_unit>0 AND quantity>0
                 ) sell"
            );
            let _budget = self.ingest_budget.acquire().await?;
            quotes.extend(
                FlipQuote::find_by_statement(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    sql,
                    bindings,
                ))
                .all(&self.db)
                .await?,
            );
        }
        Ok(quotes)
    }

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
        // Two stacks tie the suggested list price. Every stack is above
        // the price used for scoring, and the purchase is on another world.
        let prices = [497_978, 497_978, 497_980, 497_996, 497_997, 545_000];
        db.add_listings(
            prices
                .into_iter()
                .enumerate()
                .map(|(i, price)| listing(&format!("Face{i}"), price))
                .collect(),
            ItemId(50337),
            world,
        )
        .await
        .unwrap();
        db.get_connection().execute_unprepared(
            "DELETE FROM sale_history WHERE world_id=30001 AND sold_item_id=9001;
             INSERT INTO unknown_final_fantasy_character(id,name) VALUES(30001,'Observer') ON CONFLICT DO NOTHING;
             INSERT INTO sale_history(world_id,sold_item_id,quantity,price_per_item,buying_character_id,hq,sold_date)
             VALUES(30001,9001,1,120,30001,true,'2026-12-15 01:02:03'),
                   (30001,9001,1,150,30001,false,'2026-12-14 01:02:03');"
        ).await.unwrap();
        let offer = |item_id, hq, world_id, list_price, capped_price| FlipOffer {
            item_id,
            hq,
            world_id,
            list_price,
            capped_price,
        };
        let quotes = db
            .flip_quotes(
                30001,
                &[
                    offer(9001, true, 30001, 119, 120),
                    offer(9001, false, 30001, 150, 149),
                    offer(9002, true, 30002, 150, 150),
                    offer(50337, false, 30002, 497_978, 495_737),
                ],
            )
            .await
            .unwrap();
        let hq = quotes.iter().find(|q| q.item_id == 9001 && q.hq).unwrap();
        assert_eq!(
            (hq.price, hq.quantity, hq.home_floor),
            (Some(120), Some(5), Some(120))
        );
        let counts = |q: &FlipQuote| (q.home_listings, q.at_list, q.competing);
        // Count stacks, not units. A custom listing estimate can also be below the cap.
        assert_eq!(counts(hq), (1, 0, 1));
        assert_eq!(
            counts(quotes.iter().find(|q| q.item_id == 9001 && !q.hq).unwrap()),
            (1, 1, 0)
        );
        let empty = quotes.iter().find(|q| q.item_id == 9002).unwrap();
        assert_eq!(empty.price, None);
        assert_eq!(counts(empty), (0, 0, 0));
        let face = quotes.iter().find(|q| q.item_id == 50337).unwrap();
        assert_eq!(face.home_floor, Some(497_978));
        assert_eq!(counts(face), (6, 2, 0));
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
