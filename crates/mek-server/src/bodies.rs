//! Reading webhook bodies, which strangers can send too: only a whole body shows whether its signature is
//! right.

use axum::body::{Body, Bytes, to_bytes};
use mek_core::clock::lock;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::oneshot;

/// How many bodies are read at once. Each takes up to [`mek_github::MAX_DELIVERY`] of memory: 128 MiB of
/// mek's 1 GB.
const MAX_READING: usize = 128;

/// How long a body may take. GitHub's are some 30 KB and arrive in a fraction of this.
const TIME_LIMIT: Duration = Duration::from_secs(3);

/// Why a body wasn't read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unread {
    /// Over the limit, or cut short.
    TooLarge,
    TooSlow,
    /// It was the oldest unfinished one when a newer one needed its place.
    GaveWay,
}

/// The bodies being read. There is always room for one more: when all places are taken, the body that has
/// been unfinished longest gives way. So bodies that don't end can't keep out one that does, as a limit that
/// refuses the newest would let them.
pub(crate) struct Bodies {
    time_limit: Duration,
    reading: Mutex<Reading>,
}

#[derive(Default)]
struct Reading {
    arrived: u64,
    /// By arrival. Sending to one ends its reading.
    places: BTreeMap<u64, oneshot::Sender<()>>,
}

/// A place, given back when the reading ends, however it ends.
struct Place<'a> {
    bodies: &'a Bodies,
    number: u64,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        lock(&self.bodies.reading).places.remove(&self.number);
    }
}

impl Bodies {
    pub(crate) fn new() -> Bodies {
        Bodies { time_limit: TIME_LIMIT, reading: Mutex::default() }
    }

    pub(crate) async fn read(&self, body: Body) -> Result<Bytes, Unread> {
        let (give_way, gave_way) = oneshot::channel();
        let _place = self.enter(give_way);
        tokio::select! {
            read = tokio::time::timeout(self.time_limit, to_bytes(body, mek_github::MAX_DELIVERY)) => match read {
                Ok(Ok(bytes)) => Ok(bytes),
                Ok(Err(_)) => Err(Unread::TooLarge),
                Err(_) => Err(Unread::TooSlow),
            },
            _ = gave_way => Err(Unread::GaveWay),
        }
    }

    fn enter(&self, give_way: oneshot::Sender<()>) -> Place<'_> {
        let mut reading = lock(&self.reading);
        if reading.places.len() >= MAX_READING
            && let Some((_, oldest)) = reading.places.pop_first()
        {
            let _ = oldest.send(());
        }
        let number = reading.arrived;
        reading.arrived = number.wrapping_add(1);
        reading.places.insert(number, give_way);
        Place { bodies: self, number }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{StreamExt as _, stream};
    use std::sync::Arc;

    /// A body that sends a byte and then nothing, and never ends.
    fn stalled() -> Body {
        Body::from_stream(stream::iter([Ok::<_, std::io::Error>("{")]).chain(stream::pending()))
    }

    #[tokio::test]
    async fn bodies_that_never_end_give_way_to_one_that_does() {
        let bodies = Arc::new(Bodies { time_limit: Duration::from_secs(600), ..Bodies::new() });
        let mut strangers = tokio::task::JoinSet::new();
        for _ in 0..MAX_READING * 2 {
            let bodies = bodies.clone();
            strangers.spawn(async move { bodies.read(stalled()).await });
        }
        for _ in 0..MAX_READING {
            assert_eq!(strangers.join_next().await.expect("one ends").expect("join"), Err(Unread::GaveWay));
        }
        assert_eq!(lock(&bodies.reading).places.len(), MAX_READING, "every place is taken");
        assert_eq!(bodies.read(Body::from("whole")).await, Ok(Bytes::from("whole")));

        // One that takes a moment isn't pushed out by those that come after it, until there are too many.
        let (finish, rest) = oneshot::channel::<&str>();
        let rest = stream::once(async move { rest.await.map_err(std::io::Error::other) });
        let before = lock(&bodies.reading).arrived;
        let slow = tokio::spawn({
            let bodies = bodies.clone();
            async move { bodies.read(Body::from_stream(rest)).await }
        });
        let arrived = async |count: usize| {
            while lock(&bodies.reading).arrived < before + u64::try_from(count).expect("small") {
                tokio::task::yield_now().await;
            }
        };
        arrived(1).await;
        for _ in 0..MAX_READING / 2 {
            let bodies = bodies.clone();
            strangers.spawn(async move { bodies.read(stalled()).await });
        }
        arrived(1 + MAX_READING / 2).await;
        finish.send("slow").expect("it is still read");
        assert_eq!(slow.await.expect("join"), Ok(Bytes::from("slow")));
        strangers.shutdown().await;
        assert_eq!(lock(&bodies.reading).places.len(), 0, "a caller that goes away gives its place back");
    }

    #[tokio::test]
    async fn a_body_has_a_limit_of_time_and_size() {
        let bodies = Bodies { time_limit: Duration::from_millis(10), ..Bodies::new() };
        assert_eq!(bodies.read(stalled()).await, Err(Unread::TooSlow));
        let bodies = Bodies::new();
        assert_eq!(bodies.read(Body::from(vec![0; mek_github::MAX_DELIVERY + 1])).await, Err(Unread::TooLarge));
        assert_eq!(bodies.read(Body::from(vec![0; mek_github::MAX_DELIVERY])).await.map(|b| b.len()), Ok(mek_github::MAX_DELIVERY));
        assert_eq!(lock(&bodies.reading).places.len(), 0);
    }
}
