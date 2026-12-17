//! Postgres [`Records`], over `mek-db`'s pool. An append takes an advisory lock and checks that its
//! index is the next one, so two meks never write the same entry or leave a gap.

use super::{Records, StoreError};
use mek_core::cache::BoxFut;
use mek_db::pg::Pool;

/// One lock id for every provenance append in this database.
const LOCK: i64 = 1_505_733_261;

pub struct PgRecords {
    pool: Pool,
}

fn store(e: impl std::fmt::Display) -> StoreError {
    StoreError::Store(e.to_string())
}

impl PgRecords {
    pub fn new(pool: Pool) -> Self {
        PgRecords { pool }
    }
}

impl Records for PgRecords {
    fn append<'a>(&'a self, index: u64, arrived_ms: u64, signed: &'a str) -> BoxFut<'a, Result<(), StoreError>> {
        Box::pin(async move {
            let idx = i64::try_from(index).map_err(store)?;
            let arrived = i64::try_from(arrived_ms).map_err(store)?;
            let mut client = self.pool.get().await.map_err(store)?;
            let tx = client.transaction().await.map_err(store)?;
            tx.execute("SELECT pg_advisory_xact_lock($1)", &[&LOCK]).await.map_err(store)?;
            let count: i64 = tx.query_one("SELECT count(*) FROM mek_provenance_record", &[]).await.map_err(store)?.get(0);
            if count != idx {
                return Err(StoreError::Conflict(index));
            }
            tx.execute("INSERT INTO mek_provenance_record (idx, arrived_ms, signed) VALUES ($1, $2, $3)", &[&idx, &arrived, &signed])
                .await
                .map_err(store)?;
            tx.commit().await.map_err(store)
        })
    }

    fn all(&self) -> BoxFut<'_, Result<Vec<(u64, String)>, StoreError>> {
        Box::pin(async move {
            let client = self.pool.get().await.map_err(store)?;
            let rows = client.query("SELECT arrived_ms, signed FROM mek_provenance_record ORDER BY idx", &[]).await.map_err(store)?;
            rows.iter()
                .map(|row| {
                    let arrived: i64 = row.get(0);
                    Ok((u64::try_from(arrived).map_err(store)?, row.get::<_, String>(1)))
                })
                .collect()
        })
    }
}
