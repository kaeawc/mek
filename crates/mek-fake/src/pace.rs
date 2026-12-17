//! Running the simulation against a clock: as fast as possible is the iterator itself; this is
//! real time or a multiple of it. It never sleeps: it hands out what is due by the clock, and the
//! caller decides how to wait (a real clock and a timer, or a fake clock it advances).

use crate::event::Event;
use crate::hash::whole;
use crate::sim::Simulation;
use mek_core::clock::SharedClock;

pub struct Paced {
    sim: Simulation,
    clock: SharedClock,
    start_clock_ms: u64,
    start_sim_ms: u64,
    speed: f64,
}

impl Paced {
    /// `speed` simulated seconds per second of `clock`; anything not finite and positive means 1.
    pub fn new(sim: Simulation, clock: SharedClock, speed: f64) -> Paced {
        let start_clock_ms = u64::try_from(clock.unix().as_millis()).unwrap_or(u64::MAX);
        let start_sim_ms = sim.now_ms();
        let speed = if speed.is_finite() && speed > 0.0 { speed } else { 1.0 };
        Paced { sim, clock, start_clock_ms, start_sim_ms, speed }
    }

    /// The simulated time the clock has reached.
    pub fn target_ms(&self) -> u64 {
        let now = u64::try_from(self.clock.unix().as_millis()).unwrap_or(u64::MAX);
        let elapsed = now.saturating_sub(self.start_clock_ms);
        self.start_sim_ms.saturating_add(whole(elapsed as f64 * self.speed))
    }

    /// The next event, if the clock has reached it.
    pub fn due(&mut self) -> Option<Event> {
        let target = self.target_ms();
        if self.sim.peek_at() <= target { self.sim.next() } else { None }
    }

    /// How long until the next event, in milliseconds of the clock.
    pub fn wait_ms(&mut self) -> u64 {
        let next = self.sim.peek_at();
        whole((next.saturating_sub(self.target_ms()) as f64 / self.speed).ceil())
    }

    pub fn sim(&self) -> &Simulation {
        &self.sim
    }

    pub fn sim_mut(&mut self) -> &mut Simulation {
        &mut self.sim
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Profile};
    use crate::universe::Universe;
    use mek_core::clock::Fake;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn only_what_the_clock_reached_is_due() {
        let sim = Universe::new(Config::profile(Profile::SmallTeam).seed(1)).expect("valid").simulate();
        let clock = Fake::at_unix(1_000);
        let mut paced = Paced::new(sim, Arc::new(clock.clone()), 60.0);
        while paced.due().is_some() {}
        let target = paced.target_ms();
        assert!(paced.sim_mut().peek_at() > target, "nothing due is left behind");
        let wait = paced.wait_ms();
        clock.advance(Duration::from_millis(wait));
        assert!(paced.due().is_some(), "the next event is due once the clock gets there");
        clock.advance(Duration::from_secs(600));
        let mut n = 0;
        while let Some(e) = paced.due() {
            assert!(e.at_ms <= paced.target_ms());
            n += 1;
        }
        assert!(n > 0, "ten minutes at 60x is ten hours of a team");
    }
}
