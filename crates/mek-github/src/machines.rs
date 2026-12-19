//! What a pipeline's machine functions run on: [`Machines`], which `mek serve` fills with a
//! [`Dispatcher`](mek_machines::dispatch::Dispatcher) over Fly when it has the settings for one.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mek_machines::dispatch::{Dispatcher, Done, Request};
use mek_machines::job::Spec;
use mek_machines::provider::{Pool, Provider};
use mek_machines::{RunnerDispatcher, Size};

/// A boxed future that owns what it needs: a machine job outlives the call that started it.
pub type Running = Pin<Box<dyn Future<Output = Result<Done, String>> + Send + 'static>>;

/// Runs a spec on a machine paid for by `tenant`, for job `job` of mek-runs. `pool` names the repository when
/// the machine may be a warm slot that keeps its build between jobs (`MEK_MACHINE_SLOTS`).
pub trait Machines: Send + Sync + 'static {
    fn run(&self, tenant: String, pool: Option<Pool>, job: String, size: Size, spec: Spec) -> Running;
}

/// The tenant's own runners (`on: "mac"`): nothing is booked, as a runner costs mek nothing.
impl Machines for Arc<RunnerDispatcher> {
    fn run(&self, tenant: String, _pool: Option<Pool>, _job: String, _size: Size, spec: Spec) -> Running {
        let dispatcher = self.clone();
        Box::pin(async move { RunnerDispatcher::run(&dispatcher, &tenant, spec).await.map_err(|e| e.to_string()) })
    }
}

impl<P: Provider + 'static> Machines for Arc<Dispatcher<P>> {
    fn run(&self, tenant: String, pool: Option<Pool>, job: String, size: Size, spec: Spec) -> Running {
        let dispatcher = self.clone();
        Box::pin(async move {
            let key = Some(dispatch_key(&spec));
            Dispatcher::run(&dispatcher, Request { key, tenant, job, size, spec, pool }).await.map_err(|e| e.to_string())
        })
    }
}

/// What makes two dispatches the same job: the commit, the workspace, the function and its command. A mek that
/// starts again runs the pull request's pipeline again, with new job ids; with this key, the job it dispatches
/// finds the machine an earlier start left running and takes its report rather than start another
/// ([`Dispatcher::run`]). Tokens and presigned URLs differ between dispatches, so they are left out.
fn dispatch_key(spec: &Spec) -> String {
    let mek_machines::job::Source::Tarball { commit, .. } = &spec.source;
    serde_json::json!([commit, spec.workspace, spec.function, spec.argv]).to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use mek_machines::fetch::Fetch;
    use mek_machines::job::Source;

    use super::*;

    fn spec(token: &str, argv: &[&str]) -> Spec {
        Spec {
            id: format!("id-{token}"),
            function: "lint".to_owned(),
            source: Source::Tarball { url: format!("https://example.invalid/{token}"), token: token.to_owned(), commit: "abc".to_owned() },
            workspace: String::new(),
            prepare: vec![],
            fetch: Fetch::default(),
            argv: argv.iter().map(|&a| a.to_owned()).collect(),
            env: BTreeMap::new(),
            time_limit_secs: 600,
        }
    }

    #[test]
    fn a_dispatch_key_is_the_same_for_the_same_job_with_new_tokens_and_differs_by_command() {
        assert_eq!(dispatch_key(&spec("t1", &["cargo", "clippy"])), dispatch_key(&spec("t2", &["cargo", "clippy"])));
        assert_ne!(dispatch_key(&spec("t1", &["cargo", "clippy"])), dispatch_key(&spec("t1", &["cargo", "test"])));
    }
}
