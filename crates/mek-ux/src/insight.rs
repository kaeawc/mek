//! A trend as Insights says it: a sentence of how it moved since last week, and whether that is
//! better or worse. Trends that moved lead with their cause; those that didn't fold (PRODUCT.md,
//! "Insights say what changed and why"). `mek queue trends` gives the same fields.

/// How a value is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Count,
    Hours,
    Percent,
    Dollars,
    /// A duration in seconds, written "1m 48s".
    Seconds,
}

impl Unit {
    pub fn write(self, v: f32) -> String {
        match self {
            // `+ 0.0` turns a rounded -0 into 0.
            Unit::Count => format!("{}", v.round() + 0.0),
            Unit::Hours => format!("{v:.1} h"),
            Unit::Percent => format!("{}%", v.round() + 0.0),
            Unit::Dollars => format!("${v:.2}"),
            Unit::Seconds => {
                let s = v.round().max(0.0);
                let m = (s / 60.0).floor();
                if m >= 1.0 { format!("{m}m {:02}s", s - m * 60.0) } else { format!("{s}s") }
            }
        }
    }
}

/// Which way a trend went, for the person reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Moved {
    Worse,
    Better,
    /// Within a tenth of last week's value (two points, for a percentage), or the same when
    /// written: not worth a line.
    Same,
}

/// One trend: last week's value against this week's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trend {
    /// What it measures, as a noun phrase that can start a sentence: "Flaky runs".
    pub name: &'static str,
    pub unit: Unit,
    pub before: f32,
    pub now: f32,
    /// Whether more is better.
    pub up_is_good: bool,
}

impl Trend {
    /// Better or worse when it moved by a tenth or more of last week's value (two points or more
    /// for a percentage); the same otherwise, and whenever both are written the same.
    pub fn moved(&self) -> Moved {
        let delta = (self.now - self.before).abs();
        let small = match self.unit {
            Unit::Percent => delta < 2.0,
            _ => delta / self.before.abs().max(f32::EPSILON) < 0.1,
        };
        if small || self.unit.write(self.before) == self.unit.write(self.now) {
            Moved::Same
        } else if (self.now > self.before) == self.up_is_good {
            Moved::Better
        } else {
            Moved::Worse
        }
    }

    /// "Flaky runs fell from 6 to 1." or "Cost held at $0.64."
    pub fn sentence(&self) -> String {
        let (a, b) = (self.unit.write(self.before), self.unit.write(self.now));
        match self.moved() {
            Moved::Same => format!("{} held at {b}.", self.name),
            _ if self.now > self.before => format!("{} rose from {a} to {b}.", self.name),
            _ => format!("{} fell from {a} to {b}.", self.name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn trend(before: f32, now: f32, up_is_good: bool) -> Trend {
        Trend { name: "Flaky runs", unit: Unit::Count, before, now, up_is_good }
    }

    #[test]
    fn a_trend_says_how_it_moved() {
        assert_eq!(trend(6.0, 1.0, false).moved(), Moved::Better);
        assert_eq!(trend(6.0, 1.0, false).sentence(), "Flaky runs fell from 6 to 1.");
        assert_eq!(trend(2.4, 3.1, false).moved(), Moved::Worse);
        assert_eq!(trend(52.0, 61.0, true).moved(), Moved::Better);
        assert_eq!(trend(0.62, 0.64, false).moved(), Moved::Same);
        let cost = Trend { name: "Cost a day", unit: Unit::Dollars, before: 0.62, now: 0.64, up_is_good: false };
        assert_eq!(cost.sentence(), "Cost a day held at $0.64.");
        let merge = Trend { name: "Time to merge", unit: Unit::Hours, before: 2.4, now: 3.1, up_is_good: false };
        assert_eq!(merge.sentence(), "Time to merge rose from 2.4 h to 3.1 h.");
        let pass = |before, now| Trend { name: "Main's pass rate", unit: Unit::Percent, before, now, up_is_good: true };
        assert_eq!(pass(96.0, 87.0).moved(), Moved::Worse, "nine points is a move, though under a tenth");
        assert_eq!(pass(96.0, 95.0).moved(), Moved::Same);
        assert_eq!(pass(0.5, 0.6).moved(), Moved::Same, "written the same, it held");
        assert_eq!(Unit::Count.write(-0.4), "0");
        assert_eq!(Unit::Seconds.write(108.0), "1m 48s");
        assert_eq!(Unit::Seconds.write(65.0), "1m 05s");
        assert_eq!(Unit::Seconds.write(42.0), "42s");
    }

    #[test]
    fn worse_comes_before_better_and_the_unmoved_last() {
        let mut v = [Moved::Same, Moved::Better, Moved::Worse];
        v.sort();
        assert_eq!(v, [Moved::Worse, Moved::Better, Moved::Same]);
    }
}
