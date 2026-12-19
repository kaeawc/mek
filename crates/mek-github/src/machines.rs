//! What a pipeline's machine functions run on: [`Machines`], which `mek serve` fills with a
//! [`Dispatcher`](mek_machines::dispatch::Dispatcher) over Fly when it has the settings for one.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mek_machines::Size;
use mek_machines::dispatch::{Dispatcher, Done, Request};
use mek_machines::job::Spec;
use mek_machines::provider::Provider;

/// A boxed future that owns what it needs: a machine job outlives the call that started it.
pub type Running = Pin<Box<dyn Future<Output = Result<Done, String>> + Send + 'static>>;

/// Runs a spec on a machine paid for by `tenant`, for job `job` of mek-runs.
pub trait Machines: Send + Sync + 'static {
    fn run(&self, tenant: String, job: String, size: Size, spec: Spec) -> Running;
}

impl<P: Provider + 'static> Machines for Arc<Dispatcher<P>> {
    fn run(&self, tenant: String, job: String, size: Size, spec: Spec) -> Running {
        let dispatcher = self.clone();
        Box::pin(async move { Dispatcher::run(&dispatcher, Request { tenant, job, size, spec }).await.map_err(|e| e.to_string()) })
    }
}
