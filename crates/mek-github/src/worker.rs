//! Looks at the waiting pull requests, one at a time.

use crate::api::{Error, Github, Http, MAX_WAIT};
use crate::lock::{Conclusion, JUDGE, Judge, Verdict};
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

/// How often one look compares again because the pull request moved meanwhile.
const MAX_ROUNDS: usize = 3;

/// Takes pull requests from the queue and posts their checks.
///
/// **A check sits on a commit, not on a pull request.** Two pull requests can have the same commit and
/// different targets, and GitHub shows the newest check of a name for both. So mek compares only with the
/// default branch, and then a commit has one question and one answer. A pull request for another branch
/// gets no check until it is retargeted. Giving each target a check of its own was the other way, but then
/// no one name could be required.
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
    /// It isn't for the default branch.
    OtherTarget,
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
        let (repository, number) = (&job.repository, job.number);
        match self.attempts(job).await {
            Ok(outcome) => tracing::info!(%repository, number, ?outcome, "looked at a pull request"),
            Err(error) => {
                tracing::error!(%repository, number, %error, "could not check a pull request");
                match self.give_up(job).await {
                    Ok(posted) => tracing::warn!(%repository, number, posted, "gave up on a pull request"),
                    Err(error) => tracing::error!(%repository, number, %error, "could not settle what the pull request shows"),
                }
            }
        }
    }

    async fn attempts(&self, job: &Job) -> Result<Outcome, Error> {
        self.retry.run(|_| self.try_once(job), |e: &Error| if e.is_transient() { Retry::Retry } else { Retry::Stop }).await
    }

    /// [`Worker::check`], and after a rate limit that ends soon, the wait for its end.
    async fn try_once(&self, job: &Job) -> Result<Outcome, Error> {
        let outcome = self.check(job).await;
        if let Err(Error::RateLimited { wait, .. }) = &outcome
            && *wait <= MAX_WAIT
        {
            self.retry.sleeper().sleep(*wait).await;
        }
        outcome
    }

    /// Posts a red "not judged", once, so that a pull request doesn't wait for a check that never comes.
    /// False if there is nothing to say: no check is due, or an earlier one is there and stays. If GitHub
    /// doesn't say whether one is there, it posts nothing either: it could cover a right answer.
    ///
    /// Another mek can post its answer between that question and this check. Then it looks at the pull request
    /// once more, which puts an answer back on top.
    async fn give_up(&self, job: &Job) -> Result<bool, Error> {
        let github = self.github.installation(job.installation, &job.repository).await?;
        let pull = github.pull(job.number).await?;
        if !pull.open || !pull.into_default || github.newest_check(&pull.head).await?.is_some() {
            return Ok(false);
        }
        // No commit in the id: the next event for this pull request is judged as if this weren't here.
        let id = format!("{JUDGE} gave up");
        github.post_check(&pull.head, &id, &Verdict::gave_up()).await?;
        if github.all_checks(&pull.head).await?.iter().any(|other| *other != id) {
            self.attempts(job).await?;
        }
        Ok(true)
    }

    /// Posts the check unless it is there. Safe to repeat from the start, after any failure.
    ///
    /// After posting it looks again: another mek (two run during a deploy) may have posted a newer answer
    /// meanwhile, which this one just covered. Whoever posts last looks last, so the newest check is right.
    async fn check(&self, job: &Job) -> Result<Outcome, Error> {
        let github = self.github.installation(job.installation, &job.repository).await?;
        let mut posted = None;
        for _ in 0..MAX_ROUNDS {
            let pull = github.pull(job.number).await?;
            if !pull.open {
                return Ok(posted.unwrap_or(Outcome::Closed));
            }
            if !pull.into_default {
                return Ok(posted.unwrap_or(Outcome::OtherTarget));
            }
            let base = github.merge_base(&pull.base, &pull.head).await?;
            // Everything the verdict depends on, besides the commit the check is on.
            let id = format!("{JUDGE} {base}");
            if github.newest_check(&pull.head).await?.as_deref() == Some(&id) {
                return Ok(posted.unwrap_or(Outcome::AlreadyPosted));
            }
            let verdict = self.judge.judge(github.lockfile(&base).await?, github.lockfile(&pull.head).await?).await?;
            github.post_check(&pull.head, &id, &verdict).await?;
            posted = Some(Outcome::Posted(verdict.conclusion));
        }
        Ok(posted.unwrap_or(Outcome::AlreadyPosted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MAX_ANSWER;
    use crate::fake::{FakeGithub, Trouble, delivery, sha, sign};
    use crate::lock::{MAX_LOCK, Report};
    use crate::webhook::{Answer, Signature};
    use mek_core::clock::{Clock as _, Fake};
    use mek_core::retry::Instant;

    struct App {
        github: Arc<FakeGithub>,
        receiver: Receiver,
        worker: Worker<Instant>,
        pem: String,
        clock: SharedClock,
    }

    /// A `Cargo.lock` with one published package. A change of only its checksum is a problem.
    fn lockfile(checksum: &str) -> String {
        format!("version = 4\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\nsource = \"registry+x\"\nchecksum = \"{checksum}\"\n")
    }

    /// An App whose GitHub has pull request 5, from `sha(1)` on main to `sha(2)`, which changes a checksum
    /// in `Cargo.lock`. Main has moved on to `sha(3)`.
    fn app() -> App {
        let pem = mek_testkit::rsa_key();
        let clock: SharedClock = Arc::new(Fake::default());
        let github = Arc::new(FakeGithub::new(&pem, clock.clone()));
        github.lock_at(&sha(1), &lockfile("one"));
        github.lock_at(&sha(2), &lockfile("two"));
        github.lock_at(&sha(3), &lockfile("three"));
        github.pull(5, &sha(2), &sha(3), &sha(1));
        app_at(github, pem, clock)
    }

    fn app_at(github: Arc<FakeGithub>, pem: String, clock: SharedClock) -> App {
        let settings = FakeGithub::settings(&pem, "https://api.github.com");
        let (receiver, worker) = start(settings, github.clone(), clock.clone(), Instant::default());
        App { github, receiver, worker, pem, clock }
    }

    impl App {
        /// A second mek for the same GitHub.
        fn another(&self) -> App {
            app_at(self.github.clone(), self.pem.clone(), self.clock.clone())
        }

        fn deliver(&self, action: &str) {
            self.deliver_for(action, 5);
        }

        fn deliver_for(&self, action: &str, number: u64) {
            let body = delivery(action, number);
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
        assert_eq!(app.checks(), [expected(2, "failure", 1)]);
        let check = app.github.checks().remove(0);
        assert_eq!((check["name"].as_str(), check["status"].as_str()), (Some("mek / Cargo.lock"), Some("completed")));
        assert_eq!(check["output"]["title"], "1 problem");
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
        assert_eq!(app.checks(), [expected(2, "failure", 1)]);

        // An old delivery after a push: mek looks at what is there now, not at what was sent.
        app.github.lock_at(&sha(4), &lockfile("one"));
        app.github.pull(5, &sha(4), &sha(3), &sha(1));
        app.deliver("opened");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "failure", 1), expected(4, "success", 1)]);

        app.github.close(5);
        app.deliver("reopened");
        app.work().await;
        assert_eq!(app.checks().len(), 2, "a closed pull request gets no check");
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
        assert_eq!(app.checks(), [expected(2, "failure", 1)]);
        assert_eq!(app.worker.retry.sleeper().recorded().len(), 2);
    }

    #[tokio::test]
    async fn a_failure_that_stays_is_not_repeated_and_doesnt_stop_the_worker() {
        for trouble in [Trouble::Status(401), Trouble::Status(403), Trouble::Status(404), Trouble::TokenAsText] {
            let app = app();
            app.github.trouble(trouble);
            app.deliver("opened");
            app.work().await;
            let gave_up = format!("{} failure {JUDGE} gave up", sha(2));
            assert_eq!(app.checks(), std::slice::from_ref(&gave_up), "the pull request doesn't wait for nothing");
            assert_eq!(app.worker.retry.sleeper().recorded().len(), 0);
            app.deliver("opened");
            app.work().await;
            assert_eq!(app.checks(), [gave_up, expected(2, "failure", 1)], "and is judged at the next event");
        }
    }

    /// GitHub stays broken where it matters: the check says so, once, and covers no earlier answer.
    #[tokio::test]
    async fn giving_up_posts_a_red_check_and_keeps_an_earlier_one() {
        let app = app();
        app.github.trouble(Trouble::Broken("/repos/octo/repo/contents/"));
        for _ in 0..2 {
            app.deliver("opened");
            app.work().await;
            assert_eq!(app.checks(), [format!("{} failure {JUDGE} gave up", sha(2))]);
        }
        assert_eq!(app.github.checks()[0]["output"]["title"], "Not judged");
        assert_eq!(app.worker.retry.sleeper().recorded().len(), 6, "three retries each");
    }

    /// GitHub doesn't list the commit's checks, so mek can't know whether a right answer is there.
    #[tokio::test]
    async fn giving_up_covers_no_answer_that_it_cant_see() {
        let app = app();
        app.github.lock_at(&sha(2), &lockfile("one"));
        app.deliver("opened");
        app.work().await;
        app.github.trouble(Trouble::Broken("/repos/octo/repo/commits/"));
        app.deliver("synchronize");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "success", 1)]);
    }

    /// Another mek's answer arrives between this one's last look and its "not judged".
    #[tokio::test]
    async fn giving_up_just_after_another_mek_answered_puts_the_answer_back() {
        let app = app();
        app.github.lock_at(&sha(2), &lockfile("one"));
        let other = app.another();
        other.deliver("opened");
        other.work().await;
        let answer = app.github.checks().remove(0);
        app.github.forget_checks();

        app.github.trouble(Trouble::Status(401));
        app.github.trouble(Trouble::Overtaken(answer));
        app.deliver("opened");
        app.work().await;
        let good = expected(2, "success", 1);
        assert_eq!(app.checks(), [good.clone(), format!("{} failure {JUDGE} gave up", sha(2)), good]);
    }

    /// A 403 is a rate limit only if its headers say so, and a long one isn't waited for.
    #[tokio::test]
    async fn a_rate_limit_is_waited_for_within_a_minute() {
        let now = Fake::default().unix().as_secs();
        let limited = |status, headers: &[(&'static str, u64)]| Trouble::Limited(status, headers.to_vec());
        let cases = [
            (limited(403, &[("retry-after", 7)]), Some(7)),
            (limited(429, &[("retry-after", 60)]), Some(60)),
            (limited(403, &[("x-ratelimit-remaining", 0), ("x-ratelimit-reset", now + 30)]), Some(30)),
            (limited(403, &[("x-ratelimit-remaining", 0)]), Some(60)),
            (limited(403, &[("x-ratelimit-remaining", 0), ("x-ratelimit-reset", now + 3600)]), None),
            (limited(429, &[("retry-after", u64::MAX)]), None),
            (limited(403, &[("x-ratelimit-remaining", 12)]), None),
        ];
        for (trouble, wait) in cases {
            let app = app();
            app.github.trouble(trouble);
            app.deliver("opened");
            app.work().await;
            let slept = app.worker.retry.sleeper().recorded();
            assert_eq!(slept.first().map(Duration::as_secs), wait, "then a moment before the retry: {slept:?}");
            let conclusion = if wait.is_some() { expected(2, "failure", 1) } else { format!("{} failure {JUDGE} gave up", sha(2)) };
            assert_eq!(app.checks(), [conclusion]);
        }
    }

    /// The regression of the review of #3: pull request 6 has the same commit as 5, for a branch that already
    /// has its `Cargo.lock`. Compared with that branch nothing changes, and a green check for 6 would have
    /// covered 5's grey or red one.
    #[tokio::test]
    async fn another_pull_request_with_the_same_commit_never_turns_its_check_green() {
        for conclusion in ["neutral", "failure"] {
            for order in [[5, 6], [6, 5]] {
                let app = app();
                if conclusion == "neutral" {
                    app.github.remove_lock(&sha(1));
                    app.github.remove_lock(&sha(2));
                }
                app.github.lock_at(&sha(6), &lockfile("two"));
                app.github.pull_into("has-it-already", 6, &sha(2), &sha(6), &sha(6));
                for number in order {
                    app.deliver_for("opened", number);
                    app.work().await;
                }
                app.deliver_for("reopened", 6);
                app.work().await;
                assert_eq!(app.checks(), [expected(2, conclusion, 1)], "{order:?}");
            }
        }
    }

    /// Retargeting doesn't take a check back or cover it, and a pull request that comes to the default branch
    /// is judged then.
    #[tokio::test]
    async fn a_retargeted_pull_request_is_judged_only_against_the_default_branch() {
        let app = app();
        app.github.lock_at(&sha(6), &lockfile("two"));
        app.github.pull_into("has-it-already", 5, &sha(2), &sha(6), &sha(6));
        app.deliver("opened");
        app.work().await;
        assert_eq!(app.checks().len(), 0);
        app.github.pull(5, &sha(2), &sha(3), &sha(1));
        app.deliver("edited");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "failure", 1)]);
        app.github.pull_into("has-it-already", 5, &sha(2), &sha(6), &sha(6));
        app.deliver("edited");
        app.work().await;
        assert_eq!(app.checks(), [expected(2, "failure", 1)]);
    }

    /// Two meks work during a deploy. The slow one began before main took in a part of the branch, so its
    /// answer is old when it arrives last. It notices and puts the newer one back on top.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_old_answer_that_arrives_last_doesnt_stay_on_top() {
        let (began, has_began) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let released = std::sync::Mutex::new(Some(released));
        let problem = |old: &str| if old == lockfile("one") { vec!["x".to_owned()] } else { Vec::new() };
        let judge = move |old: &str, _: &str| {
            if let Some(released) = mek_core::clock::lock(&released).take() {
                let _ = began.send(());
                let _ = released.recv();
            }
            Ok(Report { problems: problem(old), ..Report::default() })
        };
        let mut slow = app();
        slow.worker.judge = Judge::with(judge, Duration::from_secs(30));
        let mut quick = slow.another();
        quick.worker.judge = Judge::with(move |old, _| Ok(Report { problems: problem(old), ..Report::default() }), Duration::from_secs(30));
        let github = slow.github.clone();

        slow.deliver("opened");
        let slow = tokio::spawn(async move { slow.work().await });
        tokio::task::spawn_blocking(move || has_began.recv()).await.expect("join").expect("the slow one began");
        github.pull(5, &sha(2), &sha(3), &sha(3));
        quick.deliver("synchronize");
        quick.work().await;
        assert_eq!(quick.checks(), [expected(2, "success", 3)]);
        release.send(()).expect("the slow one waits");
        slow.await.expect("join");
        assert_eq!(quick.checks(), [expected(2, "success", 3), expected(2, "failure", 1), expected(2, "success", 3)]);
    }

    thread_local! {
        static LOG: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    struct ThisThread;

    impl std::io::Write for ThisThread {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            LOG.with_borrow_mut(|log| log.extend_from_slice(bytes));
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Keeps what each thread logs, for that thread. The subscriber is the whole process's: `cargo test` runs
    /// the tests as threads of one, and with a subscriber for one thread only, tracing lets whichever thread
    /// logs a line first decide whether anyone wants it. Then this test's lines went missing.
    fn keep_logs() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(|| ThisThread).finish();
            tracing::subscriber::set_global_default(subscriber).expect("the only one");
            // For the lines that another thread reached while that was going on.
            tracing::callsite::rebuild_interest_cache();
        });
    }

    /// A finding starts with a name the pull request's author chose. It is in the check, as text, and not
    /// in the log at all.
    #[tokio::test]
    async fn findings_go_to_the_check_and_never_to_the_log() {
        keep_logs();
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
        let log = String::from_utf8(LOG.take()).expect("text");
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
