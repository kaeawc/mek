//! The one live model: a stream of status records (`crate::activity`) applied to state. Every
//! surface renders from the `Feed`, so nothing is requested twice.
//!
//! A `Source` is the seam: today the in-app `Generator`, deterministic from a seed; later the
//! server's push of mek-fake's event stream. The shell pulls from it on a timer while the page is
//! visible, and not at all while it is hidden.

use crate::activity::{Kind, Record, Status};

/// Where records come from. `pull` returns the records due by `now` (seconds).
pub trait Source {
    fn pull(&mut self, now: f64) -> Vec<Record>;
}

/// How many points a trend keeps.
pub const SERIES_LEN: usize = 24;

/// Trends the surfaces draw as sparklines, extended once per pulled batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    /// Spend this month, in dollars.
    pub spend: Vec<f32>,
    /// Jobs waiting.
    pub depth: Vec<f32>,
    /// main's pass rate over the last runs, 0 to 1.
    pub health: Vec<f32>,
    /// Agent updates per batch.
    pub agents: Vec<f32>,
}

fn push(v: &mut Vec<f32>, x: f32) {
    v.push(x);
    if v.len() > SERIES_LEN {
        v.remove(0);
    }
}

/// The state the stream builds: records by id, in the order first seen, and the trends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub records: Vec<Record>,
    pub series: Series,
    /// Running totals the trends sample.
    spend: f32,
    depth: f32,
    passes: u32,
    runs: u32,
    agents: u32,
}

impl Feed {
    /// Applies one record: a known id changes in place; a new one goes at the end.
    pub fn apply(&mut self, r: Record) {
        match &r {
            r if r.id.contains("/main/run-") => {
                self.runs += 1;
                if r.state == Status::Done {
                    self.passes += 1;
                }
                self.spend += 0.04;
            }
            r if r.app == "claude-code" => self.agents += 1,
            r if r.id.starts_with("queue/") => self.depth = f32::from(r.progress.unwrap_or(0)) / 10.0,
            _ => {}
        }
        match self.records.iter_mut().find(|x| x.id == r.id) {
            Some(x) => *x = r,
            None => self.records.push(r),
        }
    }

    /// Applies a batch and extends the trends by one point.
    pub fn apply_all(&mut self, rs: Vec<Record>) -> bool {
        if rs.is_empty() {
            return false;
        }
        self.agents = 0;
        for r in rs {
            self.apply(r);
        }
        push(&mut self.series.spend, 14.82 + self.spend);
        push(&mut self.series.depth, self.depth);
        push(&mut self.series.health, if self.runs == 0 { 1.0 } else { self.passes as f32 / self.runs as f32 });
        push(&mut self.series.agents, self.agents as f32);
        true
    }

    /// The live decisions: blocked records, newest first.
    pub fn decisions(&self) -> Vec<&Record> {
        self.records.iter().rev().filter(|r| r.needs_you()).collect()
    }

    /// Everything else, which folds.
    pub fn handled(&self) -> impl Iterator<Item = &Record> {
        self.records.iter().filter(|r| !r.needs_you())
    }

    pub fn get(&self, id: &str) -> Option<&Record> {
        self.records.iter().find(|r| r.id == id)
    }
}

/// A deterministic stream of plausible activity, a few records a second.
#[derive(Clone, Debug)]
pub struct Generator {
    state: u64,
    next_at: f64,
    n: u32,
}

/// Records at most per pull, so a long pause doesn't flood the screen.
const MAX_PULL: usize = 12;

impl Generator {
    pub fn new(seed: u64) -> Self {
        Self { state: seed ^ 0x9e37_79b9_7f4a_7c15, next_at: 0.0, n: 0 }
    }

    /// splitmix64.
    fn rand(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.rand() % n.max(1)
    }

    fn record(&mut self) -> Record {
        self.n += 1;
        let n = self.n;
        let repos = ["ledger", "gateway", "site"];
        let repo = repos[self.below(3) as usize];
        match self.below(20) {
            0 => Record::blocked(&format!("{repo}/{}/review", 430 + n), "mek", Kind::Permission)
                .title(&format!("#{} needs your review", 430 + n)),
            1..=6 => {
                let k = self.below(17);
                Record::new(&format!("{repo}/{}/agent", 380 + k), "claude-code", Status::Working)
                    .title(&format!("#{} agent working", 380 + k))
                    .progress(((n * 7 + k as u32) % 100) as u8)
            }
            7..=11 => {
                let ok = self.below(10) != 0;
                Record::new(&format!("ledger/main/run-{}", 8816 + n), "mek", if ok { Status::Done } else { Status::Error }).title(&format!(
                    "run {} {}",
                    8816 + n,
                    if ok { "green" } else { "red" }
                ))
            }
            12..=14 => Record::new(&format!("{repo}/{}/merge", 420 + n), "mek", Status::Done).title(&format!("#{} merged", 420 + n)),
            15..=17 => Record::new("ledger/412/ci/test-e2e", "mek", Status::Working).title("test-e2e running").progress((n % 100) as u8),
            _ => Record::new("queue/ledger", "mek", Status::Working).title("queue").progress(self.below(50) as u8),
        }
    }
}

impl Source for Generator {
    fn pull(&mut self, now: f64) -> Vec<Record> {
        let mut out = Vec::new();
        while self.next_at <= now && out.len() < MAX_PULL {
            out.push(self.record());
            // 3 to 5 records a second.
            self.next_at += 0.2 + self.below(130) as f64 / 1000.0;
        }
        if self.next_at <= now {
            self.next_at = now;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applying the stream gives the same records as applying only each id's last record.
    #[test]
    fn a_stream_lands_where_its_final_records_do() {
        let mut g = Generator::new(7);
        let stream: Vec<Record> = (1..=40).flat_map(|t| g.pull(t as f64 * 0.5)).collect();
        assert!(stream.len() > 40, "a few a second");
        let mut live = Feed::default();
        for r in stream.clone() {
            live.apply(r);
        }
        let mut last: Vec<Record> = Vec::new();
        for r in &stream {
            if !last.iter().any(|x| x.id == r.id) {
                last.push(stream.iter().rev().find(|x| x.id == r.id).cloned().unwrap_or_else(|| r.clone()));
            }
        }
        let mut fin = Feed::default();
        for r in last {
            fin.apply(r);
        }
        assert_eq!(live.records, fin.records);
    }

    #[test]
    fn the_generator_is_deterministic_for_its_seed() {
        let run = |seed| {
            let mut g = Generator::new(seed);
            (1..=20).flat_map(|t| g.pull(f64::from(t))).collect::<Vec<_>>()
        };
        assert_eq!(run(3), run(3));
        assert_ne!(run(3), run(4));
    }

    #[test]
    fn trends_extend_and_stay_short() {
        let mut g = Generator::new(1);
        let mut f = Feed::default();
        for t in 1..=60 {
            f.apply_all(g.pull(f64::from(t)));
        }
        assert_eq!(f.series.spend.len(), SERIES_LEN);
        assert!(f.series.spend.windows(2).all(|w| w[1] >= w[0]), "spend only grows");
        assert!(!f.apply_all(Vec::new()), "an empty batch changes nothing");
    }
}
