//! Batch name lookups that survive a corrupt `name` row.
//!
//! The listings endpoint loads the retainers behind every listing and the
//! buyers behind the last 200 sales in one `IN (..)` query each. If a single
//! row in that batch holds a `name` that is not valid UTF-8, sqlx refuses to
//! decode the whole result set ("error occurred while decoding column "name":
//! invalid utf-8 sequence ..."), and every item that row ever listed or bought
//! answers `500` forever.
//!
//! Postgres doesn't re-validate text on read, so bytes damaged after they were
//! written (the same box has reported ClickHouse checksum failures from single
//! bit flips) come back as-is. When the strict query fails that way, these
//! helpers re-read the batch with `name` as raw bytes, decode it lossily
//! (U+FFFD for the damaged bytes), and `warn!` the ids of the damaged rows so
//! they can be repaired. The normal path is the plain sea-orm query, so
//! healthy batches cost nothing extra.

use std::fmt::Debug;

use itertools::Itertools;
use sea_orm::{
    ColumnTrait, DbBackend, DbErr, EntityTrait, FromQueryResult, QueryFilter, QuerySelect,
    sea_query::Expr,
};
use tracing::warn;

use crate::{
    UltrosDb,
    entity::{retainer, unknown_final_fantasy_character},
};

/// Whether `err` is sqlx refusing to decode a text column as UTF-8.
///
/// sea-orm wraps the sqlx error in a `RuntimeErr` whose shape differs between
/// versions, so this matches the rendered message, which is the stable part
/// (and what production reports): `Query Error: error occurred while decoding
/// column "name": invalid utf-8 sequence of 1 bytes from index 10`.
pub fn is_utf8_decode_error(err: &DbErr) -> bool {
    let message = err.to_string();
    message.contains("decoding column") && message.contains("invalid utf-8")
}

/// SQL that yields the stored bytes of the `name` column without decoding it.
fn raw_name_expr(backend: DbBackend) -> Expr {
    match backend {
        // `textsend` is text's binary send function: the stored bytes, as
        // bytea, with no validation. (A `::bytea` cast would instead run
        // bytea's input parser and mangle names containing backslashes.)
        DbBackend::Postgres => Expr::cust(r#"textsend("name")"#),
        _ => Expr::cust(r#"CAST("name" AS BLOB)"#),
    }
}

fn decode_lossy<Id: Debug>(table: &str, id: Id, bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(name) => name,
        Err(err) => {
            let name = String::from_utf8_lossy(err.as_bytes()).into_owned();
            warn!(
                table,
                ?id,
                lossy_name = %name,
                error = %err.utf8_error(),
                "corrupt name: stored bytes are not valid UTF-8, serving a lossy decode"
            );
            name
        }
    }
}

#[derive(FromQueryResult)]
struct RawRetainer {
    id: i32,
    world_id: i32,
    retainer_city_id: i32,
    name: Vec<u8>,
}

#[derive(FromQueryResult)]
struct RawCharacter {
    id: i32,
    name: Vec<u8>,
}

impl UltrosDb {
    /// Retainers with the given ids. A row with a corrupt `name` is returned
    /// with a lossily decoded name instead of failing the whole batch.
    pub(crate) async fn retainers_by_ids(
        &self,
        ids: impl IntoIterator<Item = i32>,
    ) -> Result<Vec<retainer::Model>, DbErr> {
        let ids: Vec<i32> = ids.into_iter().unique().collect();
        match retainer::Entity::find()
            .filter(retainer::Column::Id.is_in(ids.iter().copied()))
            .all(&self.db)
            .await
        {
            Err(err) if is_utf8_decode_error(&err) => {}
            result => return result,
        }
        use retainer::Column;
        let rows = retainer::Entity::find()
            .select_only()
            .column(Column::Id)
            .column(Column::WorldId)
            .column(Column::RetainerCityId)
            .column_as(raw_name_expr(self.db.get_database_backend()), "name")
            .filter(Column::Id.is_in(ids))
            .into_model::<RawRetainer>()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| retainer::Model {
                id: row.id,
                world_id: row.world_id,
                retainer_city_id: row.retainer_city_id,
                name: decode_lossy("retainer", row.id, row.name),
            })
            .collect())
    }

    /// Sale buyers with the given ids. A row with a corrupt `name` is
    /// returned with a lossily decoded name instead of failing the batch.
    pub(crate) async fn buyers_by_ids(
        &self,
        ids: impl IntoIterator<Item = i32>,
    ) -> Result<Vec<unknown_final_fantasy_character::Model>, DbErr> {
        use unknown_final_fantasy_character::{Column, Entity, Model};
        let ids: Vec<i32> = ids.into_iter().unique().collect();
        match Entity::find()
            .filter(Column::Id.is_in(ids.iter().copied()))
            .all(&self.db)
            .await
        {
            Err(err) if is_utf8_decode_error(&err) => {}
            result => return result,
        }
        let rows = Entity::find()
            .select_only()
            .column(Column::Id)
            .column_as(raw_name_expr(self.db.get_database_backend()), "name")
            .filter(Column::Id.is_in(ids))
            .into_model::<RawCharacter>()
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| Model {
                id: row.id,
                name: decode_lossy("unknown_final_fantasy_character", row.id, row.name),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::{ConnectionTrait, Database};

    use super::*;

    /// Two healthy rows and one whose `name` is "Mog" followed by a lone
    /// 0xFF byte, which is the shape production hits ("invalid utf-8
    /// sequence of 1 bytes from index N").
    async fn db_with_a_corrupt_name() -> UltrosDb {
        let connection = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE retainer (id INTEGER PRIMARY KEY, world_id INTEGER NOT NULL, name TEXT NOT NULL, retainer_city_id INTEGER NOT NULL)",
            "CREATE TABLE unknown_final_fantasy_character (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE)",
            "INSERT INTO retainer VALUES (1, 10, 'Dawnkeeper', 1), (2, 10, CAST(X'4D6F67FF' AS TEXT), 2), (3, 20, '静语', 3)",
            "INSERT INTO unknown_final_fantasy_character VALUES (1, 'Buyer One'), (2, CAST(X'4D6F67FF' AS TEXT)), (3, '猫小胖')",
        ] {
            connection.execute_unprepared(sql).await.unwrap();
        }
        UltrosDb::from_connection(connection)
    }

    /// Reproduces the production failure: the plain sea-orm batch query
    /// errors on the whole batch because of one row.
    #[tokio::test]
    async fn the_strict_batch_query_fails_on_one_corrupt_row() {
        let db = db_with_a_corrupt_name().await;
        let err = retainer::Entity::find()
            .filter(retainer::Column::Id.is_in([1, 2, 3]))
            .all(db.get_connection())
            .await
            .unwrap_err();
        assert!(is_utf8_decode_error(&err), "{err}");
        assert!(
            err.to_string()
                .contains("invalid utf-8 sequence of 1 bytes from index 3"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn retainers_survive_a_corrupt_name() {
        let db = db_with_a_corrupt_name().await;
        let mut retainers = db.retainers_by_ids([3, 1, 2, 1]).await.unwrap();
        retainers.sort_by_key(|r| r.id);
        assert_eq!(
            retainers,
            [
                retainer::Model {
                    id: 1,
                    world_id: 10,
                    name: "Dawnkeeper".into(),
                    retainer_city_id: 1,
                },
                retainer::Model {
                    id: 2,
                    world_id: 10,
                    name: "Mog\u{FFFD}".into(),
                    retainer_city_id: 2,
                },
                retainer::Model {
                    id: 3,
                    world_id: 20,
                    name: "静语".into(),
                    retainer_city_id: 3,
                },
            ]
        );
    }

    #[tokio::test]
    async fn buyers_survive_a_corrupt_name() {
        let db = db_with_a_corrupt_name().await;
        let mut buyers = db.buyers_by_ids([1, 2, 3]).await.unwrap();
        buyers.sort_by_key(|b| b.id);
        let names: Vec<_> = buyers.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Buyer One", "Mog\u{FFFD}", "猫小胖"]);
    }

    #[tokio::test]
    async fn healthy_batches_and_empty_batches_take_the_normal_path() {
        let db = db_with_a_corrupt_name().await;
        let retainers = db.retainers_by_ids([1, 3]).await.unwrap();
        assert_eq!(retainers.len(), 2);
        assert!(db.retainers_by_ids([]).await.unwrap().is_empty());
        assert!(db.buyers_by_ids([]).await.unwrap().is_empty());
    }

    /// The Postgres path (`textsend`) against a real server, in production's
    /// shape: UTF8 server and UTF8 client, so Postgres hands the stored bytes
    /// over unchecked and sqlx is the one that rejects them. Postgres refuses
    /// invalid UTF-8 on input, so the fixture plants it the way a bit flip on
    /// disk would look: through a binary-coercible `bytea -> text` cast, which
    /// copies bytes without validation. That needs a superuser (the scratch
    /// container's user is one), so never point this at a shared database.
    ///
    /// ```text
    /// docker run -d --name ultros-lossy-pg -e POSTGRES_PASSWORD=scratch \
    ///   -e POSTGRES_USER=scratch -p 127.0.0.1:62971:5432 postgres:17-alpine
    /// LOSSY_NAMES_TEST_DATABASE_URL=postgres://scratch:scratch@127.0.0.1:62971/scratch \
    ///   cargo test -p ultros-db lossy_names -- --ignored
    /// ```
    #[tokio::test]
    #[ignore = "requires a scratch superuser PostgreSQL via LOSSY_NAMES_TEST_DATABASE_URL"]
    async fn postgres_textsend_path_survives_a_corrupt_name() {
        let url = std::env::var("LOSSY_NAMES_TEST_DATABASE_URL").unwrap();
        let connection = Database::connect(url).await.unwrap();
        for sql in [
            "DROP TABLE IF EXISTS retainer, unknown_final_fantasy_character",
            "DROP CAST IF EXISTS (bytea AS text)",
            "CREATE TABLE retainer (id INTEGER PRIMARY KEY, world_id INTEGER NOT NULL, name TEXT NOT NULL, retainer_city_id INTEGER NOT NULL)",
            "CREATE TABLE unknown_final_fantasy_character (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE)",
            "CREATE CAST (bytea AS text) WITHOUT FUNCTION",
            r"INSERT INTO retainer VALUES (1, 10, 'Back\slash', 1), (2, 10, '\x4d6f67ff'::bytea::text, 2)",
            r"INSERT INTO unknown_final_fantasy_character VALUES (1, '猫小胖'), (2, '\x4d6f67ff'::bytea::text)",
            "DROP CAST (bytea AS text)",
        ] {
            connection.execute_unprepared(sql).await.unwrap();
        }
        let db = UltrosDb::from_connection(connection);
        let err = retainer::Entity::find()
            .all(db.get_connection())
            .await
            .unwrap_err();
        assert!(is_utf8_decode_error(&err), "{err}");

        let mut retainers = db.retainers_by_ids([1, 2]).await.unwrap();
        retainers.sort_by_key(|r| r.id);
        let names: Vec<_> = retainers.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, [r"Back\slash", "Mog\u{FFFD}"]);

        let mut buyers = db.buyers_by_ids([1, 2]).await.unwrap();
        buyers.sort_by_key(|b| b.id);
        let names: Vec<_> = buyers.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["猫小胖", "Mog\u{FFFD}"]);
    }

    #[test]
    fn only_utf8_decode_errors_take_the_fallback() {
        assert!(is_utf8_decode_error(&DbErr::Custom(
            r#"error occurred while decoding column "name": invalid utf-8 sequence of 1 bytes from index 10"#.into()
        )));
        assert!(!is_utf8_decode_error(&DbErr::Custom("boom".into())));
        assert!(!is_utf8_decode_error(&DbErr::RecordNotFound("1".into())));
    }
}
