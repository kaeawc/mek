//! Looks at the waiting pull requests, one at a time.

use crate::api::{Error, Github, Http};
use crate::lock::{Conclusion, JUDGE, Judge};
use crate::queue::{Job, Queue};
use crate::settings::Settings;
use crate::webhook::Receiver;
use mek_core::clock::SharedClock;
use mek_core::retry::{Executor, Policy, Sleeper, Verdict as Retry};
use ring::hmac;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

/// The two halves of the App: what takes deliveries, and what acts on them.
pub fn start<S: Sleeper>(settings: Settings, http: Arc<dyn Http>, clock: SharedClock, sleeper: S) -> (Receiver, Worker<S>) {
    let queue = Arc::new(Queue::default());
    let receiver = Receiver {
        secret: hmac::Key::new(hmac::HMAC_SHA256, settings.webhook_secret.0.as_bytes()),
        repositories: settings.repositories,
        queue: queue.clone(),
    };
    let policy = Policy { max_attempts: 4, initial: Duration::from_secs(1), max_delay: Duration::from_secs(30), ..Policy::default() };
    let github = Github { http, api: settings.api, app_id: settings.app_id, key: settings.key, clock };
    (receiver, Worker { queue, github, retry: Executor::new(policy, sleeper), judge: Judge::new() })
}

/// Takes pull requests from the queue and posts their checks.
pub struct Worker<S> {
    queue: Arc<Queue>,
    github: Github,
    retry: Executor<S>,
    judge: Judge,
}

/// What a look at a pull request came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Closed,
    AlreadyPosted,
    Posted(Conclusion),
}

impl<S: Sleeper> Worker<S> {
    /// Works until `stop` resolves and the queue is empty. Dropped earlier, it loses what is waiting.
    pub async fn run(self, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        let mut stopping = false;
        loop {
            if let Some(job) = self.queue.take(stopping) {
                self.look(&job).await;
            } else if stopping {
                return;
            } else {
                tokio::select! {
                    () = self.queue.added() => {}
                    () = &mut stop => stopping = true,
                }
            }
        }
    }

    /// Looks at one pull request and logs what came of it. The log has nothing the pull request's author
    /// wrote: what was found is in the check only.
    async fn look(&self, job: &Job) {
        let attempts = self.retry.run(|_| self.check(job), |e: &Error| if e.is_transient() { Retry::Retry } else { Retry::Stop });
        let (repository, number) = (&job.repository, job.number);
        match attempts.await {
            Ok(outcome) => tracing::info!(%repository, number, ?outcome, "looked at a pull request"),
            Err(error) => tracing::error!(%repository, number, %error, "could not check a pull request"),
        }
    }

    /// Posts the check unless it is there. Safe to repeat from the start, after any failure.
    async fn check(&self, job: &Job) -> Result<Outcome, Error> {
        let github = self.github.installation(job.installation, &job.repository).await?;
        let pull = github.pull(job.number).await?;
        if !pull.open {
            return Ok(Outcome::Closed);
        }
        let base = github.merge_base(&pull.base, &pull.head).await?;
        // Everything the verdict depends on, besides the commit the check is on.
        let id = format!("{JUDGE} {base}");
        if github.has_check(&pull.head, &id).await? {
            return Ok(Outcome::AlreadyPosted);
        }
        let verdict = self.judge.judge(github.lockfile(&base).await?, github.lockfile(&pull.head).await?).await?;
        github.post_check(&pull.head, &id, &verdict).await?;
        Ok(Outcome::Posted(verdict.conclusion))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MAX_ANSWER;
    use crate::fake::{FakeGithub, Trouble, delivery, sha, sign};
    use crate::lock::{MAX_LOCK, Report};
    use crate::webhook::{Answer, Signature};
    use mek_core::clock::Fake;
    use mek_core::retry::Instant;

    struct App {
        github: Arc<FakeGithub>,
        receiver: Receiver,
        worker: Worker<Instant>,
    }

    /// An App whose GitHub has pull request 5, from `sha(1)` on main to `sha(2)`, which changes
    /// `Cargo.lock`. Main has moved on to `sha(3)`.
    fn app() -> App {
        let pem = mek_testkit::rsa_key();
        let clock: SharedClock = Arc::new(Fake::default());
        let github = Arc::new(FakeGithub::new(&pem, clock.clone()));
        github.lock_at(&sha(1), "one");
        github.lock_at(&sha(2), "two");
        github.lock_at(&sha(3), "three");
        github.pull(5, &sha(2), &sha(3), &sha(1));
        let (receiver, worker) = start(FakeGithub::settings(&pem, "https://api.github.com"), github.clone(), clock, Instant::default());
        App { github, receiver, worker }
    }

    impl App {
        fn deliver(&self, action: &str) {
            let body = delivery(action, 5);
            let signature = Signature::parse(sign(&body).as_bytes()).expect("a signature");
            assert_eq!(self.receiver.receive(&signature, Some(b"pull_request"), &body), Answer::Queued);
        }

        async fn work(&self) {
            while let Some(job) = self.worker.queue.take(false) {
                self.worker.look(&job).await;
            }
        }

        /// Each posted check as `commit conclusion id`.
        fn checks(&self) -> Vec<String> {
            let text = |c: &serde_json::Value, key: &str| c[key].as_str().unwrap_or_default().to_owned();
            let line = |c: &serde_json::Value| format!("{} {} {}", text(c, "head_sha"), text(c, "conclusion"), text(c, "external_id"));
            self.github.checks().iter().map(line).collect()
        }
    }

    fn expected(head: u8, conclusion: &str, base: u8) -> String {
        format!("{} {conclusion} {JUDGE} {}", sha(head), sha(base))
    }

    /// The fake checks the App's token, the installation's, and what each may do.
    #[tokio::test]
    async fn a_delivery_becomes_one_check_on_the_pull_requests_commit() {
        let app = app();
        app.deliver("opened");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "neutral", 1)]);
        let check = app.github.checks().remove(0);
        assert_eq!((check["name"].as_str(), check["status"].as_str()), (Some("mek / Cargo.lock"), Some("completed")));
        assert_eq!(check["output"]["title"], "Changed, not judged");
        assert_eq!(app.github.files_read(), [sha(1), sha(2)], "where the branch left main, not main as it is now");
    }

    /// GitHub repeats a delivery when someone asks it to, and a captured one can be sent again.
    #[tokio::test]
    async fn a_replayed_delivery_changes_nothing() {
        let app = app();
        for action in ["opened", "opened", "synchronize", "reopened"] {
            app.deliver(action);
            app.work().await;
        }
        assert_eq!(app.checks(), [expected(2, "neutral", 1)]);

        // An old delivery after a push: mek looks at what is there now, not at what was sent.
        app.github.lock_at(&sha(4), "one");
        app.github.pull(5, &sha(4), &sha(3), &sha(1));
        app.deliver("opened");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "neutral", 1), expected(4, "success", 1)]);

        // Another target branch is another question about the same commit.
        app.github.pull(5, &sha(4), &sha(3), &sha(3));
        app.deliver("edited");
        app.work().await;
        assert_eq!(app.checks().last(), Some(&expected(4, "neutral", 3)));

        app.github.close(5);
        app.deliver("reopened");
        app.work().await;
        assert_eq!(app.checks().len(), 3, "a closed pull request gets no check");
    }

    #[tokio::test]
    async fn a_failure_that_may_pass_is_tried_again_and_posts_once() {
        let app = app();
        // The second answer is lost after GitHub did the work: the retry finds the check.
        for trouble in [Trouble::Status(502), Trouble::LostAfter("POST /repos/octo/repo/check-runs")] {
            app.github.trouble(trouble);
        }
        app.deliver("opened");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "neutral", 1)]);
        assert_eq!(app.worker.retry.sleeper().recorded().len(), 2);
    }

    #[tokio::test]
    async fn a_failure_that_stays_is_not_repeated_and_doesnt_stop_the_worker() {
        for trouble in [Trouble::Status(401), Trouble::Status(404), Trouble::TokenAsText] {
            let app = app();
            app.github.trouble(trouble);
            app.deliver("opened");
            app.work().await;
            assert_eq!((app.checks().len(), app.worker.retry.sleeper().recorded().len()), (0, 0));
            app.deliver("opened");
            app.work().await;
            assert_eq!(app.checks().len(), 1);
        }
    }

    /// Keeps what is logged on this thread.
    #[derive(Clone, Default)]
    struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            mek_core::clock::lock(&self.0).extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A finding starts with a name the pull request's author chose. It is in the check, as text, and not
    /// in the log at all.
    #[tokio::test]
    async fn findings_go_to_the_check_and_never_to_the_log() {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || writer.clone()).finish();
        let _logging = tracing::subscriber::set_default(subscriber);
        let limit = Duration::from_secs(30);
        let finding = || "::error::x @someone".to_owned();
        let judges = [
            Judge::with(move |_, _| Ok(Report { problems: vec![finding()], ..Report::default() }), limit),
            Judge::with(move |_, _| Err(finding()), limit),
        ];
        for judge in judges {
            let mut app = app();
            app.worker.judge = judge;
            app.deliver("opened");
            app.work().await;
            assert_eq!(app.checks(), [expected(2, "failure", 1)]);
            let summary = app.github.checks()[0]["output"]["summary"].as_str().expect("a summary").to_owned();
            assert!(summary.contains("```\n::error::x @someone\n```"), "{summary}");
        }
        let log = String::from_utf8(mek_core::clock::lock(&log.0).clone()).expect("text");
        assert_eq!(log.matches("looked at a pull request").count(), 2, "{log}");
        assert!(!log.contains("error::") && !log.contains("someone"), "{log}");
    }

    #[tokio::test]
    async fn a_lockfile_over_the_limit_is_red() {
        // Just over mek's limit, and over what it reads of any answer.
        for length in [MAX_LOCK + 1, MAX_ANSWER + 1] {
            let app = app();
            app.github.lock_at(&sha(2), &"x".repeat(length));
            app.deliver("opened");
            app.work().await;
            assert_eq!(app.checks(), [expected(2, "failure", 1)]);
            assert_eq!(app.github.checks()[0]["output"]["title"], "Too large to judge");
            assert_eq!(app.worker.retry.sleeper().recorded().len(), 0, "asking again gives the same");
        }
    }

    /// Stopping finishes what waits, then takes no more: GitHub shows those deliveries as failed.
    #[tokio::test]
    async fn stopping_empties_the_queue_and_closes_it() {
        let app = app();
        app.deliver("opened");
        app.worker.run(std::future::ready(())).await;
        assert_eq!(app.github.checks().len(), 1);
        let body = delivery("opened", 5);
        let signature = Signature::parse(sign(&body).as_bytes()).expect("a signature");
        assert_eq!(app.receiver.receive(&signature, Some(b"pull_request"), &body), Answer::Busy);
    }
}
