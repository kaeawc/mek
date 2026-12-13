use crate::backend::DbArgs;
use crate::tlsargs::ServerTls;
use std::sync::Arc;
use std::time::Duration;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Address to listen on.
    #[arg(long, env = "MEK_ADDR", default_value = "127.0.0.1:8080")]
    addr: String,
    /// HMAC secret for `/api/token` and `/api/me`.
    #[arg(long, env = "MEK_TOKEN_SECRET", default_value = "dev-secret-change-me", hide_env_values = true)]
    token_secret: String,
    /// Grace period for in-flight requests on shutdown.
    #[arg(long, value_parser = super::duration, default_value = "10s")]
    shutdown_timeout: Duration,
    /// Apply pending migrations before serving. Without a database it warns and serves from memory.
    #[arg(long, env = "MEK_MIGRATE_ON_BOOT")]
    migrate: bool,
    /// Run background job workers in this process (Postgres-backed with --database-url).
    #[arg(long, env = "MEK_JOBS")]
    jobs: bool,
    #[command(flatten)]
    db: DbArgs,
    #[command(flatten)]
    tls: ServerTls,
}

pub(crate) async fn run(a: Args) -> anyhow::Result<()> {
    let clock: mek_core::clock::SharedClock = Arc::new(mek_core::clock::System);
    let tls = a.tls.config(&[mek_tls::ALPN_H2, mek_tls::ALPN_HTTP11])?;

    // A hosted service is deployed before its database exists, and has to pass its health check then.
    if a.db.database_url.is_none() {
        tracing::warn!("DATABASE_URL is not set: data is in memory and lost on restart");
    } else if a.migrate {
        let applied = crate::backend::migrator(&a.db, false)?.up_all().await?;
        tracing::info!(?applied, "migrations applied");
    }
    // Independent startup work in parallel (Go's bootResources errgroup).
    let (cache, job_store) = tokio::try_join!(crate::backend::cache(&a.db), async {
        if a.jobs { crate::backend::job_store(&a.db, clock.clone()).await.map(Some) } else { Ok(None) }
    })?;
    let metrics = Arc::new(mek_telemetry::metrics::Metrics::new("mek", env!("CARGO_PKG_VERSION")));
    let job_metrics = job_store.as_ref().map(|_| metrics.with_registry(mek_jobs::JobMetrics::register));
    let jobs = job_store.clone().zip(job_metrics.clone()).map(|(s, m)| mek_jobs::Client::new(s, clock.clone()).with_metrics(m));

    let state = mek_server::AppState::new(mek_server::Config {
        token_secret: a.token_secret.into_bytes(),
        store: crate::backend::user_store(&a.db)?,
        cache,
        clock: clock.clone(),
        jobs,
        metrics,
        ..Default::default()
    });
    #[cfg(feature = "web")]
    let app = mek_server::router_with_fallback(state.clone(), mek_web::router());
    #[cfg(not(feature = "web"))]
    let app = mek_server::router(state.clone());
    let listener = tokio::net::TcpListener::bind(&a.addr).await?;
    let scheme = if tls.is_some() { "https" } else { "http" };
    tracing::info!(
        addr = %listener.local_addr()?,
        postgres = a.db.database_url.is_some(),
        valkey = a.db.valkey_url.is_some(),
        jobs = a.jobs,
        "listening on {scheme}://{} (h1 + h2{})",
        listener.local_addr()?,
        if tls.is_some() { "" } else { "c" }
    );

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let stopped = move || {
        let mut rx = stop_rx.clone();
        async move {
            let _ = rx.wait_for(|s| *s).await;
        }
    };
    let worker =
        job_store.zip(job_metrics).map(|(store, m)| tokio::spawn(super::jobs::runner(store, clock.clone()).metrics(m).run(stopped())));

    let shutdown = {
        let state = state.clone();
        async move {
            mek_server::shutdown_signal().await;
            tracing::info!("shutdown requested; failing readiness and draining");
            state.set_shutting_down();
            let _ = stop_tx.send(true);
        }
    };
    mek_server::serve(
        listener,
        app,
        mek_server::ServeOptions { tls, shutdown_timeout: a.shutdown_timeout, ..Default::default() },
        shutdown,
    )
    .await?;
    if let Some(w) = worker {
        let _ = w.await;
    }
    Ok(())
}
