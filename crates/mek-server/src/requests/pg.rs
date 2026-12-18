//! Postgres [`Requests`], over `mek-db`'s pool (migration `000012_stranger_requests`). An add takes an
//! advisory lock for its repository, so the count against [`MAX_KEPT`] and the insert happen as one.

use super::{MAX_KEPT, MAX_LIST, NewRequest, Request, Requests, StoreError};
use mek_core::cache::BoxFut;
use mek_db::pg::Pool;
use mek_settings::store::Scope;

/// The lock's first half: every request added in this database. The second is the repository's hash.
const LOCK: i32 = 1_505_733_263;

pub struct PgRequests {
    pool: Pool,
}

fn store(e: impl std::fmt::Display) -> StoreError {
    StoreError::Store(e.to_string())
}

impl PgRequests {
    pub fn new(pool: Pool) -> Self {
        PgRequests { pool }
    }
}

fn names(scope: &Scope) -> (&str, &str) {
    (scope.tenant_name(), scope.repository_name().unwrap_or_default())
}

impl Requests for PgRequests {
    fn add<'a>(&'a self, request: &'a NewRequest) -> BoxFut<'a, Result<u64, StoreError>> {
        Box::pin(async move {
            let (tenant, repository) = names(&request.scope);
            let at_ms = i64::try_from(request.at_ms).map_err(store)?;
            let kept = i64::try_from(MAX_KEPT).map_err(store)?;
            let mut client = self.pool.get().await.map_err(store)?;
            let tx = client.transaction().await.map_err(store)?;
            let at = format!("{tenant}/{repository}");
            tx.execute("SELECT pg_advisory_xact_lock($1, hashtext($2))", &[&LOCK, &at]).await.map_err(store)?;
            let count: i64 = tx
                .query_one("SELECT count(*) FROM mek_stranger_request WHERE tenant = $1 AND repository = $2", &[&tenant, &repository])
                .await
                .map_err(store)?
                .get(0);
            if count >= kept {
                return Err(StoreError::Full);
            }
            let row = tx
                .query_one(
                    "INSERT INTO mek_stranger_request (at_ms, tenant, repository, title, body) VALUES ($1, $2, $3, $4, $5) RETURNING id",
                    &[&at_ms, &tenant, &repository, &request.title, &request.body],
                )
                .await
                .map_err(store)?;
            let id = u64::try_from(row.get::<_, i64>(0)).map_err(store)?;
            tx.commit().await.map_err(store)?;
            Ok(id)
        })
    }

    fn list<'a>(&'a self, scope: &'a Scope, limit: usize) -> BoxFut<'a, Result<Vec<Request>, StoreError>> {
        Box::pin(async move {
            let (tenant, repository) = names(scope);
            let limit = i64::try_from(limit.min(MAX_LIST)).map_err(store)?;
            let client = self.pool.get().await.map_err(store)?;
            let rows = client
                .query(
                    "SELECT id, at_ms, title, body FROM mek_stranger_request WHERE tenant = $1 AND repository = $2 ORDER BY id DESC LIMIT $3",
                    &[&tenant, &repository, &limit],
                )
                .await
                .map_err(store)?;
            rows.iter()
                .map(|row| {
                    Ok(Request {
                        id: u64::try_from(row.get::<_, i64>("id")).map_err(store)?,
                        at_ms: u64::try_from(row.get::<_, i64>("at_ms")).map_err(store)?,
                        scope: scope.clone(),
                        title: row.get("title"),
                        body: row.get("body"),
                    })
                })
                .collect()
        })
    }
}
