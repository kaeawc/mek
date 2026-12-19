//! Postgres [`Unpushed`], over `mek-db`'s pool. Writes serialize on an advisory lock, so a record's
//! quota check and its insert happen as one, and pruning can't race a record. `now` is Unix seconds from
//! the caller's clock, so the in-memory and Postgres stores prune identically.

use super::{ChangeId, Error, Limits, Manifest, Quarantine, Unpushed};
use mek_core::cache::BoxFut;
use mek_db::pg::tokio_postgres::Transaction;
use mek_db::pg::tokio_postgres::types::ToSql;
use mek_db::pg::{Pool, PooledClient};
use std::time::Duration;

/// One lock id for every unpushed write in this database.
const LOCK: i64 = 1_505_733_260;

pub struct PgUnpushed {
    pool: Pool,
    limits: Limits,
}

fn store(e: impl std::fmt::Display) -> Error {
    Error::Store(e.to_string())
}

impl PgUnpushed {
    pub fn new(pool: Pool) -> Self {
        PgUnpushed { pool, limits: Limits::default() }
    }

    /// The same, with a smaller quota for tests.
    pub fn with_limits(pool: Pool, limits: Limits) -> Self {
        PgUnpushed { pool, limits }
    }

    async fn client(&self) -> Result<PooledClient, Error> {
        self.pool.get().await.map_err(store)
    }

    async fn lock(tx: &Transaction<'_>) -> Result<(), Error> {
        tx.execute("SELECT pg_advisory_xact_lock($1)", &[&LOCK]).await.map_err(store).map(drop)
    }

    /// `SELECT hash, size FROM mek_blob WHERE hash IN (...)`, with one parameter per hash.
    async fn blob_rows(tx: &Transaction<'_>, hashes: &[String]) -> Result<Vec<(String, i64)>, Error> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders: Vec<String> = (1..=hashes.len()).map(|n| format!("${n}")).collect();
        let sql = format!("SELECT hash, size FROM mek_blob WHERE hash IN ({})", placeholders.join(","));
        let params: Vec<&(dyn ToSql + Sync)> = hashes.iter().map(|h| h as &(dyn ToSql + Sync)).collect();
        let rows = tx.query(&sql, &params[..]).await.map_err(store)?;
        Ok(rows.iter().map(|row| (row.get("hash"), row.get("size"))).collect())
    }

    async fn record_pg(&self, manifest: &Manifest, now: Duration) -> Result<ChangeId, Error> {
        let now = i64::try_from(now.as_secs()).map_err(store)?;
        let mut client = self.client().await?;
        let tx = client.transaction().await.map_err(store)?;
        Self::lock(&tx).await?;

        let again = "SELECT id FROM mek_unpushed_change WHERE repository = $1 AND manifest_hash = $2";
        if let Some(row) = tx.query_opt(again, &[&manifest.repository, &manifest.hash.as_slice()]).await.map_err(store)? {
            let id: ChangeId = row.get(0);
            tx.commit().await.map_err(store)?;
            return Ok(id);
        }

        let count: i64 = tx
            .query_one(
                "SELECT (SELECT count(*) FROM mek_unpushed_change WHERE repository = $1) \
                        + (SELECT count(*) FROM mek_quarantine WHERE repository = $1)",
                &[&manifest.repository],
            )
            .await
            .map_err(store)?
            .get(0);
        if usize::try_from(count).map_err(store)? >= self.limits.max_changes_per_repo {
            return Err(Error::Quota(format!("the repository keeps at most {} changes", self.limits.max_changes_per_repo)));
        }

        // The byte quota: the distinct blobs the repository already references, plus what this manifest
        // adds. A blob is stored once, so it counts once however many changes name it.
        let existing: std::collections::BTreeSet<String> = tx
            .query(
                "SELECT DISTINCT r.hash FROM mek_unpushed_ref r JOIN mek_unpushed_change c ON c.id = r.change_id WHERE c.repository = $1",
                &[&manifest.repository],
            )
            .await
            .map_err(store)?
            .iter()
            .map(|row| row.get("hash"))
            .collect();
        let mut combined: Vec<String> = existing.iter().cloned().collect();
        combined.extend(manifest.referenced.iter().cloned());
        combined.sort();
        combined.dedup();
        let rows = Self::blob_rows(&tx, &combined).await?;
        if rows.len() != combined.len() {
            let have: std::collections::BTreeSet<&str> = rows.iter().map(|(hash, _)| hash.as_str()).collect();
            let missing = manifest.referenced.iter().find(|hash| !have.contains(hash.as_str()));
            return Err(Error::Missing(missing.cloned().unwrap_or_default()));
        }
        let total: u64 = rows.iter().map(|(_, size)| u64::try_from(*size).unwrap_or(u64::MAX)).sum();
        if total > self.limits.max_blob_bytes_per_repo {
            return Err(Error::Quota(format!("the repository's blobs are capped at {} bytes", self.limits.max_blob_bytes_per_repo)));
        }

        let insert = "INSERT INTO mek_unpushed_change (repository, base, ref, worktree, manifest, manifest_hash, created_at) \
                      VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id";
        let id: ChangeId = tx
            .query_one(
                insert,
                &[
                    &manifest.repository,
                    &manifest.base,
                    &manifest.reference,
                    &manifest.worktree,
                    &manifest.json,
                    &manifest.hash.as_slice(),
                    &now,
                ],
            )
            .await
            .map_err(store)?
            .get(0);

        for hash in &manifest.referenced {
            tx.execute("INSERT INTO mek_unpushed_ref (change_id, hash) VALUES ($1, $2)", &[&id, &hash.as_str()]).await.map_err(store)?;
        }
        tx.commit().await.map_err(store)?;
        Ok(id)
    }
}

impl Unpushed for PgUnpushed {
    fn missing<'a>(&'a self, hashes: &'a [String]) -> BoxFut<'a, Result<Vec<String>, Error>> {
        Box::pin(async move {
            if hashes.is_empty() {
                return Ok(Vec::new());
            }
            let client = self.client().await?;
            let placeholders: Vec<String> = (1..=hashes.len()).map(|n| format!("${n}")).collect();
            let sql = format!("SELECT hash FROM mek_blob WHERE hash IN ({})", placeholders.join(","));
            let params: Vec<&(dyn ToSql + Sync)> = hashes.iter().map(|h| h as &(dyn ToSql + Sync)).collect();
            let rows = client.query(&sql, &params[..]).await.map_err(store)?;
            let have: std::collections::BTreeSet<String> = rows.iter().map(|row| row.get::<_, String>("hash")).collect();
            Ok(hashes.iter().filter(|hash| !have.contains(*hash)).cloned().collect())
        })
    }

    fn put_blob<'a>(&'a self, hash: &'a str, bytes: &'a [u8], now: Duration) -> BoxFut<'a, Result<(), Error>> {
        Box::pin(async move {
            let mut client = self.client().await?;
            let tx = client.transaction().await.map_err(store)?;
            Self::lock(&tx).await?;
            if tx.query_opt("SELECT 1 FROM mek_blob WHERE hash = $1", &[&hash]).await.map_err(store)?.is_some() {
                tx.commit().await.map_err(store)?;
                return Ok(());
            }
            let total: i64 = tx.query_one("SELECT COALESCE(SUM(size), 0)::bigint FROM mek_blob", &[]).await.map_err(store)?.get(0);
            let size = i64::try_from(bytes.len()).map_err(store)?;
            let over = u64::try_from(total).unwrap_or(u64::MAX).saturating_add(u64::try_from(size).unwrap_or(u64::MAX));
            if over > self.limits.max_blob_bytes_total {
                return Err(Error::Quota(format!("the stored blobs are capped at {} bytes", self.limits.max_blob_bytes_total)));
            }
            let now = i64::try_from(now.as_secs()).map_err(store)?;
            tx.execute("INSERT INTO mek_blob (hash, size, bytes, created_at) VALUES ($1, $2, $3, $4)", &[&hash, &size, &bytes, &now])
                .await
                .map_err(store)?;
            tx.commit().await.map_err(store)?;
            Ok(())
        })
    }

    fn blob<'a>(&'a self, hash: &'a str) -> BoxFut<'a, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            let row = client.query_opt("SELECT bytes FROM mek_blob WHERE hash = $1", &[&hash]).await.map_err(store)?;
            Ok(row.map(|row| row.get::<_, Vec<u8>>("bytes")))
        })
    }

    fn record<'a>(&'a self, manifest: &'a Manifest, now: Duration) -> BoxFut<'a, Result<ChangeId, Error>> {
        Box::pin(self.record_pg(manifest, now))
    }

    fn quarantine(&self, quarantine: &Quarantine) -> BoxFut<'_, Result<bool, Error>> {
        // Copied out before the future: the future borrows `self`, not the caller's row.
        let (repository, source, report, reason, created_at) = (
            quarantine.repository.clone(),
            quarantine.source.clone(),
            quarantine.report.clone(),
            quarantine.reason.clone(),
            quarantine.created_at,
        );
        Box::pin(async move {
            let now = i64::try_from(created_at.as_secs()).map_err(store)?;
            let mut client = self.client().await?;
            let tx = client.transaction().await.map_err(store)?;
            Self::lock(&tx).await?;
            let again = "SELECT 1 FROM mek_quarantine WHERE repository = $1 AND source = $2";
            if tx.query_opt(again, &[&repository, &source]).await.map_err(store)?.is_some() {
                tx.commit().await.map_err(store)?;
                return Ok(false);
            }
            let count: i64 = tx
                .query_one(
                    "SELECT (SELECT count(*) FROM mek_unpushed_change WHERE repository = $1) \
                            + (SELECT count(*) FROM mek_quarantine WHERE repository = $1)",
                    &[&repository],
                )
                .await
                .map_err(store)?
                .get(0);
            if usize::try_from(count).map_err(store)? >= self.limits.max_changes_per_repo {
                return Err(Error::Quota(format!("the repository keeps at most {} changes", self.limits.max_changes_per_repo)));
            }
            let report: Option<serde_json::Value> =
                report.as_deref().map(serde_json::from_str).transpose().map_err(|e| Error::Refused(e.to_string()))?;
            let insert = "INSERT INTO mek_quarantine (repository, source, report, reason, created_at) VALUES ($1, $2, $3, $4, $5)";
            tx.execute(insert, &[&repository, &source, &report, &reason, &now]).await.map_err(store)?;
            tx.commit().await.map_err(store)?;
            Ok(true)
        })
    }

    fn quarantined(&self) -> BoxFut<'_, Result<Vec<Quarantine>, Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            let rows = client
                .query("SELECT repository, source, report, reason, created_at FROM mek_quarantine ORDER BY created_at, id", &[])
                .await
                .map_err(store)?;
            Ok(rows
                .iter()
                .map(|row| Quarantine {
                    repository: row.get("repository"),
                    source: row.get("source"),
                    report: row.get::<_, Option<serde_json::Value>>("report").map(|v| v.to_string()),
                    reason: row.get("reason"),
                    created_at: Duration::from_secs(u64::try_from(row.get::<_, i64>("created_at")).unwrap_or_default()),
                })
                .collect())
        })
    }

    fn prune(&self, now: Duration, older_than: Duration) -> BoxFut<'_, Result<usize, Error>> {
        Box::pin(async move {
            let cutoff = i64::try_from(now.saturating_sub(older_than).as_secs()).map_err(store)?;
            let mut client = self.client().await?;
            let tx = client.transaction().await.map_err(store)?;
            Self::lock(&tx).await?;
            let pruned = tx.execute("DELETE FROM mek_unpushed_change WHERE created_at < $1", &[&cutoff]).await.map_err(store)?;
            let held = tx.execute("DELETE FROM mek_quarantine WHERE created_at < $1", &[&cutoff]).await.map_err(store)?;
            tx.execute(
                "DELETE FROM mek_blob b WHERE b.created_at < $1 AND NOT EXISTS (SELECT 1 FROM mek_unpushed_ref r WHERE r.hash = b.hash)",
                &[&cutoff],
            )
            .await
            .map_err(store)?;
            tx.commit().await.map_err(store)?;
            usize::try_from(pruned.saturating_add(held)).map_err(store)
        })
    }
}
