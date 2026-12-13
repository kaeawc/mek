//! How many requests one MCP server may spend. The limit at the host is one for everything that uses the
//! same account, so an agent in a circle would stop the person's other tools too.

use crate::error::Error;
use crate::model::Quota;
use mek_core::clock::{SharedClock, lock};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Far more than an agent needs at a time: some 100 runs looked at, with their jobs.
const BURST: u32 = 300;

/// One more each time this has passed, so 30 a minute: five waits for a run at their fastest.
const EACH: Duration = Duration::from_secs(2);

/// This part of the host's limit is left to the person's other tools: a fifth.
const RESERVE: u64 = 5;

/// How many runs an agent may want to change at once, and then one more each time this has passed. That is
/// as many as [`Writes`](crate::change::Writes) allow in an hour. Those that end with mek's look, as at a run
/// that has ended, count only here.
const CHANGES: u32 = 20;
const EACH_CHANGE: Duration = Duration::from_mins(1);

/// What a server has spent. Requests count, not calls: one call can need several. A call that has begun
/// goes to its end, also if it spends more than was left: half an answer could be a wrong one.
///
/// A change has a place of its own, so that reading can't use up what a cancel needs.
pub struct Budget {
    clock: SharedClock,
    requests: Bucket,
    changes: Bucket,
}

struct Bucket {
    /// When everything is there again.
    full: Mutex<Instant>,
    burst: u32,
    each: Duration,
}

impl Bucket {
    /// How long until one more fits.
    fn over(&self, full: Instant, now: Instant) -> Duration {
        full.saturating_duration_since(now).saturating_sub(self.each * (self.burst - 1))
    }
}

/// When `over` has passed. Not a second too early: the time is in whole ones.
fn after(now: u64, over: Duration) -> u64 {
    now.saturating_add(over.as_secs()).saturating_add(1)
}

impl Budget {
    pub fn new(clock: SharedClock) -> Budget {
        let bucket = |burst, each| Bucket { full: Mutex::new(clock.now()), burst, each };
        Budget { requests: bucket(BURST, EACH), changes: bucket(CHANGES, EACH_CHANGE), clock }
    }

    /// Counts one request, also one for a change: reading waits for those.
    pub(crate) fn spend(&self) {
        let mut full = lock(&self.requests.full);
        *full = (*full).max(self.clock.now()) + EACH;
    }

    /// Whether `host`, which said last that it has `quota`, may be asked something now.
    pub(crate) fn admit(&self, host: &str, quota: Option<Quota>) -> Result<(), Error> {
        let now = self.clock.unix().as_secs();
        if let Some(Quota { remaining, limit: Some(limit), resets }) = quota
            && resets > now
            && remaining < limit / RESERVE
        {
            return Err(Error::Reserved { host: host.to_owned(), remaining, limit, at: resets, now });
        }
        let over = self.requests.over(*lock(&self.requests.full), self.clock.now());
        if over.is_zero() {
            return Ok(());
        }
        let rule = format!("asks {host} at most {BURST} times at once and 30 times a minute for an agent");
        Err(Error::TooFast { rule, at: after(now, over), now })
    }

    /// Whether a run may be looked at to change it, and counts that. It may use the reserve.
    pub(crate) fn admit_change(&self, host: &str, quota: Option<Quota>) -> Result<(), Error> {
        self.any_left(host, quota)?;
        let now = self.clock.now();
        let mut full = lock(&self.changes.full);
        let over = self.changes.over(*full, now);
        if over.is_zero() {
            *full = (*full).max(now) + EACH_CHANGE;
            return Ok(());
        }
        let now = self.clock.unix().as_secs();
        let rule = format!("looks at most {CHANGES} times at once and once a minute at a run that an agent wants to change");
        Err(Error::TooFast { rule, at: after(now, over), now })
    }

    /// Whether `host` answers anything at all.
    pub(crate) fn any_left(&self, host: &str, quota: Option<Quota>) -> Result<(), Error> {
        let now = self.clock.unix().as_secs();
        match quota {
            Some(Quota { remaining: 0, resets, .. }) if resets > now => {
                Err(Error::RateLimited { host: host.to_owned(), resets: Some((resets, now)) })
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::script::{Script, context};
    use crate::fake::{FakeServer, Reply};
    use crate::{GitHub, Host, Limits, OPERATIONS, Token};
    use mek_core::clock::Fake;
    use serde_json::json;
    use std::sync::Arc;

    const NOW: u64 = 1_700_000_000;

    #[test]
    fn a_burst_is_allowed_and_then_thirty_a_minute() {
        let clock = Fake::at_unix(NOW);
        let budget = Budget::new(Arc::new(clock.clone()));
        let spend = |most: u32| (0..most).take_while(|_| budget.admit("github.com", None).map(|()| budget.spend()).is_ok()).count();
        assert_eq!(spend(1_000), 300);
        let refused = budget.admit("github.com", None).expect_err("too fast");
        assert_eq!((refused.code(), refused.exit()), ("too_fast", 6));
        assert!(matches!(refused, Error::TooFast { at, .. } if at == NOW + 3), "{refused}");
        clock.advance(Duration::from_secs(3));
        assert!(budget.admit("github.com", None).is_ok(), "at the time that it named");
        clock.advance(Duration::from_secs(57));
        assert_eq!(spend(1_000), 30);
        clock.advance(Duration::from_hours(24));
        assert_eq!(spend(1_000), 300, "never more than the burst");
    }

    #[test]
    fn a_fifth_of_the_hosts_limit_is_left_to_others() {
        let clock = Fake::at_unix(NOW);
        let budget = Budget::new(Arc::new(clock.clone()));
        let admit = |remaining, limit| budget.admit("github.com", Some(Quota { remaining, limit, resets: NOW + 1_200 }));
        assert_eq!(admit(1_000, Some(5_000)), Ok(()));
        assert_eq!(admit(0, None), Ok(()), "a host without a limit");
        let refused = admit(999, Some(5_000)).expect_err("the reserve");
        assert_eq!((refused.code(), refused.exit()), ("reserved", 6));
        assert_eq!(
            refused.to_string(),
            "github.com has 999 of 5000 requests left until 22:33 UTC, and an agent leaves the last fifth to the person's other tools; ask again in 20m"
        );
        clock.advance(Duration::from_mins(20));
        assert_eq!(admit(999, Some(5_000)), Ok(()), "what it said is out of date");
    }

    /// However much was read, also in the reserve. But its look is no way to read without a limit.
    #[test]
    fn a_change_has_a_place_of_its_own() {
        let clock = Fake::at_unix(NOW);
        let budget = Budget::new(Arc::new(clock.clone()));
        let quota = |remaining| Some(Quota { remaining, limit: Some(5_000), resets: NOW + 1_200 });
        (0..400).for_each(|_| budget.spend());
        let admitted = |most: usize| (0..most).take_while(|_| budget.admit_change("github.com", quota(1)).is_ok()).count();
        assert_eq!(admitted(1_000), 20);
        let refused = budget.admit_change("github.com", quota(1)).expect_err("too fast");
        assert_eq!(
            (refused.code(), refused.to_string().as_str()),
            (
                "too_fast",
                "mek looks at most 20 times at once and once a minute at a run that an agent wants to change; ask again at 22:14 UTC, in 61s"
            )
        );
        clock.advance(Duration::from_secs(61));
        assert_eq!(admitted(1_000), 1);
        clock.advance(Duration::from_hours(1));
        assert_eq!(admitted(1_000), 20, "never more than the burst");
    }

    #[test]
    fn a_change_stops_when_the_host_has_nothing_left() {
        let clock = Fake::at_unix(NOW);
        let budget = Budget::new(Arc::new(clock.clone()));
        let quota = |limit| Some(Quota { remaining: 0, limit, resets: NOW + 1_200 });
        for limit in [Some(5_000), None] {
            let refused = budget.admit_change("github.com", quota(limit)).expect_err("nothing left");
            assert_eq!((refused.code(), refused.ask_again()), ("rate_limited", Some(NOW + 1_200)));
        }
        clock.advance(Duration::from_mins(20));
        assert_eq!(budget.admit_change("github.com", quota(Some(5_000))), Ok(()), "what it said is out of date");
    }

    /// `run_view` asks for a run and for its jobs.
    #[tokio::test]
    async fn requests_count_and_not_calls() {
        let server = FakeServer::start(|request, _| {
            let path = request.path.split('?').next().unwrap_or_default();
            let body = if path.ends_with("/jobs") {
                json!({"jobs": []})
            } else {
                json!({
                    "id": 7, "name": "CI", "display_title": "Fix it", "event": "push", "status": "completed", "conclusion": "success",
                    "head_branch": "main", "head_sha": "a".repeat(40), "html_url": "https://github.com/o/r/actions/runs/7",
                })
            };
            Reply::json(&body)
                .with("x-ratelimit-limit", "5000")
                .with("x-ratelimit-remaining", "4000")
                .with("x-ratelimit-reset", "1700003600")
        })
        .await;
        let clock: SharedClock = Arc::new(Fake::at_unix(NOW));
        let budget = Arc::new(Budget::new(clock.clone()));
        let host = Host::parse(&server.address).expect("an address");
        let github = GitHub::new(&host, Token("not a token".into()), mek_tls::Trust::WebPki, clock).expect("a client");
        let (mut ctx, _) = context(Script::default(), Limits::TOOL);
        (ctx.backend, ctx.budget) = (Arc::new(github.counted_in(Some(budget.clone()))), Some(budget));
        let view = OPERATIONS.iter().find(|operation| operation.tool() == "run_view").expect("run_view");
        let params = || json!({"run": 7}).as_object().cloned().expect("an object");
        for call in 0..150 {
            assert!(view.call(&ctx, params()).await.is_ok(), "{call}");
        }
        let refused = view.call(&ctx, params()).await.expect_err("the burst is spent");
        assert_eq!(
            refused.to_string(),
            format!("mek asks {host} at most 300 times at once and 30 times a minute for an agent; ask again at 22:13 UTC, in 3s")
        );
        assert_eq!(server.requests().len(), 300);
        assert_eq!(ctx.backend.quota(), Some(Quota { remaining: 4_000, limit: Some(5_000), resets: 1_700_003_600 }));
    }
}
