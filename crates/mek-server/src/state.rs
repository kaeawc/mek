use crate::health::{Probe, ProbeResult, run_all};
use mek_core::clock::{SharedClock, System};
use mek_core::idgen::{IdGen, Random};
use mek_telemetry::metrics::Metrics;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;

/// How many webhook bodies are read at once. A stranger can send them too, and each takes up to
/// [`mek_github::MAX_DELIVERY`] of memory until its signature turns out wrong: 128 MiB of mek's 1 GB.
const MAX_WEBHOOK_BODIES: usize = 128;

pub struct Config {
    pub clock: SharedClock,
    pub ids: Arc<dyn IdGen>,
    pub probe_timeout: Duration,
    pub request_timeout: Duration,
    /// What `/readyz` asks, such as the database.
    pub probes: Vec<Arc<dyn Probe>>,
    /// Takes GitHub's deliveries. `None`: there is no webhook, and its path is a 404 as any other.
    pub github: Option<mek_github::Receiver>,
    /// Prometheus registry served at `/metrics`; share it to add process-wide metrics.
    pub metrics: Arc<Metrics>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            clock: Arc::new(System),
            ids: Arc::new(Random::default()),
            probe_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(10),
            probes: Vec::new(),
            github: None,
            metrics: Arc::new(Metrics::new("mek", env!("CARGO_PKG_VERSION"))),
        }
    }
}

/// Shared, cheaply cloneable application state.
#[derive(Clone)]
pub struct AppState(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub clock: SharedClock,
    pub ids: Arc<dyn IdGen>,
    pub probes: Vec<Arc<dyn Probe>>,
    pub github: Option<mek_github::Receiver>,
    /// One permit for each webhook body being read.
    pub webhook_bodies: Semaphore,
    pub metrics: Arc<Metrics>,
    pub shutting_down: AtomicBool,
    pub probe_timeout: Duration,
    pub request_timeout: Duration,
}

impl AppState {
    pub fn new(cfg: Config) -> Self {
        AppState(Arc::new(Inner {
            clock: cfg.clock,
            ids: cfg.ids,
            probes: cfg.probes,
            github: cfg.github,
            webhook_bodies: Semaphore::new(MAX_WEBHOOK_BODIES),
            metrics: cfg.metrics,
            shutting_down: AtomicBool::new(false),
            probe_timeout: cfg.probe_timeout,
            request_timeout: cfg.request_timeout,
        }))
    }

    /// Flips readiness to failing so load balancers drain before the listener closes.
    pub fn set_shutting_down(&self) {
        self.0.shutting_down.store(true, Ordering::SeqCst);
    }

    pub fn is_shutting_down(&self) -> bool {
        self.0.shutting_down.load(Ordering::SeqCst)
    }

    pub fn metrics(&self) -> &Arc<Metrics> {
        &self.0.metrics
    }

    /// Deliveries mek accepted and hasn't acted on yet.
    pub fn github_waiting(&self) -> usize {
        self.0.github.as_ref().map_or(0, mek_github::Receiver::waiting)
    }

    /// Asks every probe, in parallel.
    pub async fn probe_all(&self) -> Vec<ProbeResult> {
        run_all(&self.0.probes, self.0.probe_timeout).await
    }
}
