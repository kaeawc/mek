//! Builds storage backends from flags/env. Each backend needs its cargo feature; asking for one
//! the binary wasn't built with is an error that says which feature to enable.

#[cfg_attr(not(any(feature = "postgres", feature = "valkey")), expect(unused_imports, reason = "used by the backend features"))]
use anyhow::{Context as _, bail};
use mek_core::cache::Cache;
use mek_core::clock::SharedClock;
use mek_db::migrate::{FakeMigrator, MIGRATIONS, Migrator};
use mek_jobs::{MemStore, Store};
use std::sync::Arc;

#[derive(clap::Args, Clone, Debug, Default)]
pub(crate) struct DbArgs {
    /// Postgres URL, e.g. <postgres://user:pass@localhost:5432/app?sslmode=disable> (feature `postgres`).
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: Option<String>,
    /// Postgres URL that bypasses a connection pooler, for migrations (a session lock) and the job
    /// queue's LISTEN, which a transaction pooler such as Neon's breaks. Default: the database URL.
    #[arg(long, env = "DATABASE_URL_DIRECT", hide_env_values = true)]
    pub database_url_direct: Option<String>,
    /// Valkey URL, e.g. <redis://localhost:6379> or rediss://… (feature `valkey`).
    #[arg(long, env = "VALKEY_URL", hide_env_values = true)]
    pub valkey_url: Option<String>,
    /// Postgres pool size.
    #[arg(long, default_value_t = 16)]
    pub db_pool_size: usize,
}

impl DbArgs {
    /// The URL for work that needs its own Postgres session: the direct one, else the app's.
    pub(crate) fn session_url(&self) -> Option<&str> {
        self.database_url_direct.as_deref().or(self.database_url.as_deref())
    }
}

#[cfg(feature = "postgres")]
pub(crate) fn pool(a: &DbArgs) -> anyhow::Result<Option<mek_db::pg::Pool>> {
    a.database_url.as_deref().map(|url| mek_db::pg::pool(url, a.db_pool_size).context("postgres pool")).transpose()
}

fn require_postgres(a: &DbArgs) -> anyhow::Result<()> {
    if a.session_url().is_some() && !cfg!(feature = "postgres") {
        bail!("DATABASE_URL is set but this build lacks the `postgres` feature (cargo build -p mek --features postgres)");
    }
    Ok(())
}

#[cfg_attr(not(feature = "valkey"), expect(clippy::unused_async, reason = "awaits only with `valkey`"))]
pub(crate) async fn cache(a: &DbArgs) -> anyhow::Result<Option<Arc<dyn Cache>>> {
    let Some(url) = a.valkey_url.as_deref() else { return Ok(None) };
    #[cfg(feature = "valkey")]
    {
        let c = mek_db::valkey::ValkeyCache::connect(url).await.context("valkey")?;
        Ok(Some(Arc::new(c)))
    }
    #[cfg(not(feature = "valkey"))]
    {
        let _ = url;
        bail!("VALKEY_URL is set but this build lacks the `valkey` feature (cargo build -p mek --features valkey)")
    }
}

/// The user store: Postgres when `DATABASE_URL` is set, otherwise the seeded in-memory store.
pub(crate) fn user_store(a: &DbArgs) -> anyhow::Result<Arc<dyn mek_server::UserStore>> {
    require_postgres(a)?;
    #[cfg(feature = "postgres")]
    if let Some(p) = pool(a)? {
        return Ok(Arc::new(mek_server::PgUserStore(p)));
    }
    Ok(Arc::new(mek_server::MemoryStore::seeded(&["Ada", "Grace", "Linus", "Barbara", "Ken"])))
}

/// The job store: Postgres (with LISTEN) when `DATABASE_URL` is set, otherwise in-memory.
#[cfg_attr(not(feature = "postgres"), expect(clippy::unused_async, reason = "awaits only with `postgres`"))]
pub(crate) async fn job_store(a: &DbArgs, clock: SharedClock) -> anyhow::Result<Arc<dyn Store>> {
    require_postgres(a)?;
    #[cfg(feature = "postgres")]
    if let (Some(p), Some(url)) = (pool(a)?, a.session_url()) {
        return Ok(Arc::new(mek_jobs::PgStore::new(p, Some(url)).await.context("job store")?));
    }
    Ok(Arc::new(MemStore::new(clock)))
}

pub(crate) fn migrator(a: &DbArgs, fake: bool) -> anyhow::Result<Box<dyn Migrator>> {
    if fake {
        return Ok(Box::new(FakeMigrator::new(MIGRATIONS)));
    }
    require_postgres(a)?;
    #[cfg(feature = "postgres")]
    if let Some(url) = a.session_url() {
        // One connection at a time: the migrator holds its lock on it.
        return Ok(Box::new(mek_db::pg::PgMigrator::new(mek_db::pg::pool(url, 2).context("postgres pool")?)));
    }
    bail!("set --database-url / DATABASE_URL (or pass --fake)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_use_the_direct_url_when_there_is_one() {
        let url = |pooled: Option<&str>, direct: Option<&str>| {
            let a = DbArgs { database_url: pooled.map(str::to_owned), database_url_direct: direct.map(str::to_owned), ..DbArgs::default() };
            a.session_url().map(str::to_owned)
        };
        assert_eq!(url(None, None), None);
        assert_eq!(url(Some("pooled"), None).as_deref(), Some("pooled"));
        assert_eq!(url(Some("pooled"), Some("direct")).as_deref(), Some("direct"));
    }
}
