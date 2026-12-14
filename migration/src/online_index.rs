//! Single-column btrees used by the December listing and delivery migrations.
//! Static identifiers only. The migration session advisory lock serializes retries.
use sea_orm_migration::{
    prelude::*,
    sea_orm::{DbBackend, Statement},
};

pub(super) struct OnlineIndex {
    pub name: &'static str,
    pub table: &'static str,
    pub column: &'static str,
    pub unique: bool,
}

impl OnlineIndex {
    // An interrupted CREATE INDEX CONCURRENTLY leaves an INVALID index.
    // IF NOT EXISTS alone would silently mark that migration complete.
    async fn valid(&self, manager: &SchemaManager<'_>) -> Result<Option<bool>, DbErr> {
        let Some(row) = manager
            .get_connection()
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT i.indisvalid AND i.indisready AS valid,
                    i.indrelid = $2::regclass AND i.indisunique = $4
                    AND i.indnatts = 1 AND i.indpred IS NULL AND i.indexprs IS NULL
                    AND am.amname = 'btree' AND pg_get_indexdef(c.oid, 1, false) = $3 AS matches
             FROM pg_class c
             LEFT JOIN pg_index i ON i.indexrelid = c.oid
             LEFT JOIN pg_am am ON am.oid = c.relam
             WHERE c.oid = to_regclass($1)",
                [
                    self.name.into(),
                    self.table.into(),
                    self.column.into(),
                    self.unique.into(),
                ],
            ))
            .await?
        else {
            return Ok(None);
        };
        if row.try_get::<Option<bool>>("", "matches")? != Some(true) {
            return Err(DbErr::Custom(format!(
                "unexpected definition for {}",
                self.name
            )));
        }
        Ok(Some(row.try_get("", "valid")?))
    }

    pub async fn create(&self, manager: &SchemaManager<'_>) -> Result<(), DbErr> {
        match self.valid(manager).await? {
            Some(true) => return Ok(()),
            Some(false) => self.drop_index(manager).await?,
            None => {}
        }
        let unique = if self.unique { "UNIQUE " } else { "" };
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "CREATE {unique}INDEX CONCURRENTLY {} ON {} ({})",
                self.name, self.table, self.column
            ))
            .await?;
        Ok(())
    }

    pub async fn drop_index(&self, manager: &SchemaManager<'_>) -> Result<(), DbErr> {
        if self.valid(manager).await?.is_some() {
            manager
                .get_connection()
                .execute_unprepared(&format!("DROP INDEX CONCURRENTLY {}", self.name))
                .await?;
        }
        Ok(())
    }
}
