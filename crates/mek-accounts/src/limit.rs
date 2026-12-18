//! Token buckets per key: a network, an email address. In memory, per process, bounded: past
//! the number of keys it was made for, the buckets that have refilled go first, then the least recently used, so many
//! keys cost memory only up to the bound and never lock anyone out.
//!
//! A refused try is never counted against the key, so a person who waits gets in, and an attacker who
//! guesses another's address can slow sign-in to it but never lock it: the network's own bucket is
//! spent first.
#![deny(clippy::arithmetic_side_effects)]

use mek_core::clock::{SharedClock, lock};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A bucket's size and how fast it refills.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    /// Tries at once.
    pub burst: u32,
    /// One more try after this long.
    pub every: Duration,
}

/// Buckets of one [`Rate`], by key.
pub struct Limits {
    rate: Rate,
    max_keys: usize,
    clock: SharedClock,
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl Limits {
    pub fn new(rate: Rate, max_keys: usize, clock: SharedClock) -> Self {
        Limits { rate, max_keys: max_keys.max(1), clock, buckets: Mutex::default() }
    }

    fn tokens(&self, (tokens, at): (f64, Instant), now: Instant) -> f64 {
        let every = self.rate.every.as_secs_f64();
        let refilled = if every > 0.0 { now.saturating_duration_since(at).as_secs_f64() / every } else { f64::INFINITY };
        (tokens + refilled).min(f64::from(self.rate.burst))
    }

    /// Takes a try for `key`. `Err` says how long until the next one.
    pub fn take(&self, key: &str) -> Result<(), Duration> {
        let now = self.clock.now();
        let mut buckets = lock(&self.buckets);
        let full = f64::from(self.rate.burst);
        let left = buckets.get(key).map_or(full, |b| self.tokens(*b, now));
        if left < 1.0 {
            let wait = self.rate.every.mul_f64((1.0 - left).clamp(0.0, 1.0));
            return Err(wait.max(Duration::from_secs(1)));
        }
        if !buckets.contains_key(key) && buckets.len() >= self.max_keys {
            buckets.retain(|_, b| self.tokens(*b, now) < full);
            if buckets.len() >= self.max_keys
                && let Some(oldest) = buckets.iter().min_by_key(|(_, (_, at))| *at).map(|(k, _)| k.clone())
            {
                buckets.remove(&oldest);
            }
        }
        buckets.insert(key.to_owned(), (left - 1.0, now));
        Ok(())
    }

    /// Gives a try back, as when the one it took was for a request refused before it cost anything.
    pub fn give_back(&self, key: &str) {
        let now = self.clock.now();
        let mut buckets = lock(&self.buckets);
        if let Some(b) = buckets.get_mut(key) {
            *b = ((self.tokens(*b, now) + 1.0).min(f64::from(self.rate.burst)), now);
        }
    }

    #[cfg(test)]
    fn keys(&self) -> usize {
        lock(&self.buckets).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mek_core::clock::Fake;
    use std::sync::Arc;

    fn limits(burst: u32, every: u64, max_keys: usize) -> (Limits, Fake) {
        let clock = Fake::default();
        (Limits::new(Rate { burst, every: Duration::from_secs(every) }, max_keys, Arc::new(clock.clone())), clock)
    }

    #[test]
    fn a_key_gets_its_burst_then_one_per_interval() {
        let (l, clock) = limits(3, 60, 10);
        for _ in 0..3 {
            assert_eq!(l.take("net"), Ok(()));
        }
        assert_eq!(l.take("net"), Err(Duration::from_secs(60)));
        assert_eq!(l.take("other"), Ok(()), "another key has its own");
        clock.advance(Duration::from_secs(30));
        assert_eq!(l.take("net"), Err(Duration::from_secs(30)), "a refused try costs nothing");
        clock.advance(Duration::from_secs(30));
        assert_eq!(l.take("net"), Ok(()));
        assert!(l.take("net").is_err());
    }

    #[test]
    fn a_try_given_back_is_there_again() {
        let (l, _) = limits(1, 60, 10);
        assert_eq!(l.take("a"), Ok(()));
        l.give_back("a");
        assert_eq!(l.take("a"), Ok(()));
        l.give_back("never-taken");
        assert!(l.take("a").is_err());
    }

    #[test]
    fn keys_are_bounded_and_refilled_ones_go_first() {
        let (l, clock) = limits(2, 60, 3);
        l.take("spent").expect("take");
        l.take("spent").expect("take");
        l.take("b").expect("take");
        clock.advance(Duration::from_secs(60));
        l.take("c").expect("take");
        l.take("d").expect("take");
        assert_eq!(l.keys(), 3, "b refilled and went");
        assert!(l.take("spent").is_ok(), "one refilled");
        assert!(l.take("spent").is_err(), "and the spent key kept its count");
        for k in ["e", "f", "g", "h"] {
            l.take(k).expect("a new key always gets in");
        }
        assert_eq!(l.keys(), 3);
    }
}
