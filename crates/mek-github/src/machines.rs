//! What a pipeline's machine functions run on: [`Machines`], which `mek serve` fills with a
//! [`Dispatcher`](mek_machines::dispatch::Dispatcher) over Fly when it has the settings for one.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mek_machines::dispatch::{Dispatcher, Done, Request};
use mek_machines::job::Spec;
use mek_machines::provider::Provider;
use mek_machines::{RunnerDispatcher, Size};

/// A boxed future that owns what it needs: a machine job outlives the call that started it.
pub type Running = Pin<Box<dyn Future<Output = Result<Done, String>> + Send + 'static>>;

/// Runs a spec on a machine paid for by `tenant`, for job `job` of mek-runs. `pool` is the repository when the
/// machine may be a warm slot that keeps its build between jobs (`MEK_MACHINE_SLOTS`). `job` is also the
/// dispatch key: a mek that starts again while the job runs takes its machine's report rather than start another.
pub trait Machines: Send + Sync + 'static {
    fn run(&self, tenant: String, pool: Option<String>, job: String, size: Size, spec: Spec) -> Running;
}

/// The tenant's own runners (`on: "mac"`): nothing is booked, as a runner costs mek nothing.
impl Machines for Arc<RunnerDispatcher> {
    fn run(&self, tenant: String, _pool: Option<String>, _job: String, _size: Size, spec: Spec) -> Running {
        let dispatcher = self.clone();
        Box::pin(async move { RunnerDispatcher::run(&dispatcher, &tenant, spec).await.map_err(|e| e.to_string()) })
    }
}

impl<P: Provider + 'static> Machines for Arc<Dispatcher<P>> {
    fn run(&self, tenant: String, pool: Option<String>, job: String, size: Size, spec: Spec) -> Running {
        let dispatcher = self.clone();
        Box::pin(async move {
            Dispatcher::run(&dispatcher, Request { key: Some(job.clone()), tenant, job, size, spec, pool }).await.map_err(|e| e.to_string())
        })
    }
}
