//! A store whose connection breaks once: the work is done, and the reply is lost.

use mek_core::cache::BoxFut;
use mek_runs::{Answer, Boot, Call, Ending, Error, Found, Held, Job, JobId, MemStore, NewRun, Opened, Run, RunId, Seen, Store};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) struct Shaky {
    store: MemStore,
    replies: AtomicUsize,
    /// Which of the replies is lost, counted from 0. Looking at a run doesn't count: only the test does.
    lose: usize,
}

impl Shaky {
    pub(super) fn new(lose: usize) -> Shaky {
        Shaky { store: MemStore::default(), replies: AtomicUsize::new(0), lose }
    }

    /// Whether it came to that.
    pub(super) fn lost(&self) -> bool {
        self.replies.load(Ordering::SeqCst) > self.lose
    }

    fn reply<'a, T: Send + 'a>(&'a self, done: BoxFut<'a, Result<T, Error>>) -> BoxFut<'a, Result<T, Error>> {
        Box::pin(async move {
            let done = done.await;
            let lost = self.replies.fetch_add(1, Ordering::SeqCst) == self.lose;
            if lost { Err(Error::Store("the connection is gone".to_owned())) } else { done }
        })
    }
}

impl Store for Shaky {
    fn boot(&self) -> BoxFut<'_, Result<Boot, Error>> {
        self.reply(self.store.boot())
    }
    fn open<'a>(&'a self, boot: Boot, run: &'a NewRun) -> BoxFut<'a, Result<Opened, Error>> {
        self.reply(self.store.open(boot, run))
    }
    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Found, Error>> {
        self.reply(self.store.take_over(boot))
    }
    fn call<'a>(&'a self, held: Held, call: &'a Call) -> BoxFut<'a, Result<Job, Error>> {
        self.reply(self.store.call(held, call))
    }
    fn finish<'a>(&'a self, held: Held, job: JobId, attempt: i16, answer: &'a Answer) -> BoxFut<'a, Result<Job, Error>> {
        self.reply(self.store.finish(held, job, attempt, answer))
    }
    fn end<'a>(&'a self, held: Held, ending: Ending, summary: &'a str) -> BoxFut<'a, Result<Run, Error>> {
        self.reply(self.store.end(held, ending, summary))
    }
    fn told(&self, held: Held) -> BoxFut<'_, Result<(), Error>> {
        self.reply(self.store.told(held))
    }
    fn take_back(&self, job: JobId) -> BoxFut<'_, Result<Vec<RunId>, Error>> {
        self.reply(self.store.take_back(job))
    }
    fn look(&self, run: RunId) -> BoxFut<'_, Result<Option<Seen>, Error>> {
        self.store.look(run)
    }
}
