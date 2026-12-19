//! Money in integer cents, a machine's price, and the calendar month spending is counted in.
#![deny(clippy::arithmetic_side_effects)]

use std::fmt;
use std::time::Duration;

/// An amount of US dollars in whole cents. Sums use checked math: a price comes from outside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[must_use]
pub struct Cents(pub u64);

impl Cents {
    /// Nothing.
    pub const ZERO: Cents = Cents(0);

    /// `self + other`, or `None` when it overflows.
    pub fn checked_add(self, other: Cents) -> Option<Cents> {
        self.0.checked_add(other.0).map(Cents)
    }

    /// `self - other`, or `None` below zero.
    pub fn checked_sub(self, other: Cents) -> Option<Cents> {
        self.0.checked_sub(other.0).map(Cents)
    }

    /// `self - other`, or zero below it.
    pub fn saturating_sub(self, other: Cents) -> Cents {
        Cents(self.0.saturating_sub(other.0))
    }
}

impl fmt::Display for Cents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${}.{:02}", self.0.div_euclid(100), self.0.rem_euclid(100))
    }
}

/// A machine size and its price per hour (docs/design.md, "What Fly bills").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Size {
    /// The provider's name for it, such as `performance-2x`.
    pub name: &'static str,
    /// What an hour of it costs, in cents.
    pub cents_per_hour: u64,
}

impl Size {
    /// 2 CPUs and 4 GB on Fly, `iad`, 2026-12-13.
    pub const PERFORMANCE_2X: Size = Size { name: "performance-2x", cents_per_hour: 9 };
    /// 8 CPUs and 16 GB on Fly, `iad`, 2026-12-13.
    pub const PERFORMANCE_8X: Size = Size { name: "performance-8x", cents_per_hour: 37 };
    /// 16 CPUs and 32 GB on Fly: Fly's $33 a performance CPU for 30 days (docs.fly.io/about/pricing, read
    /// 2026-12-19) is 72.3 cents an hour, rounded up. A box's default (#277).
    pub const PERFORMANCE_16X: Size = Size { name: "performance-16x", cents_per_hour: 73 };
    /// 16 CPUs and 64 GB: [`Size::PERFORMANCE_16X`] and Fly's $6 a GB for 30 days over the 32 it includes,
    /// 26.3 cents an hour; 98.6 in all, rounded up.
    pub const PERFORMANCE_16X_64GB: Size = Size { name: "performance-16x-64gb", cents_per_hour: 99 };
    /// 16 CPUs and 128 GB, the most Fly gives 16 CPUs: 72.3 and 78.9 cents an hour, rounded up.
    pub const PERFORMANCE_16X_128GB: Size = Size { name: "performance-16x-128gb", cents_per_hour: 152 };
    /// A runner someone keeps themselves (`crate::runner`): it costs mek nothing.
    pub const OWN: Size = Size { name: "own", cents_per_hour: 0 };

    /// The sizes a box may be (#277), by the name `mek box run --size` takes.
    pub const BOXES: &'static [(&'static str, Size)] = &[
        ("8x", Size::PERFORMANCE_8X),
        ("16x", Size::PERFORMANCE_16X),
        ("16x-64gb", Size::PERFORMANCE_16X_64GB),
        ("16x-128gb", Size::PERFORMANCE_16X_128GB),
    ];

    /// The box size `name` names ([`Size::BOXES`]).
    #[must_use]
    pub fn of_box(name: &str) -> Option<Size> {
        Size::BOXES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
    }

    /// What `time` of this size costs, a started second counted whole and a part of a cent
    /// rounded up; `None` when it doesn't fit in [`Cents`].
    pub fn cost(&self, time: Duration) -> Option<Cents> {
        let secs = u128::from(time.as_secs()).checked_add(u128::from(time.subsec_nanos() > 0))?;
        let cents = u128::from(self.cents_per_hour).checked_mul(secs)?.div_ceil(3600);
        u64::try_from(cents).ok().map(Cents)
    }
}

/// A calendar month in UTC: the period the limit is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Month {
    /// The year, such as 2026.
    pub year: u64,
    /// 1 to 12.
    pub month: u8,
}

impl Month {
    /// The month that `unix`, a time since the Unix epoch, falls in.
    pub fn of(unix: Duration) -> Month {
        civil_month(unix.as_secs().div_euclid(86_400))
    }

    /// How many days it has: 28 to 31, by the Gregorian calendar.
    pub fn days(&self) -> u64 {
        match self.month {
            2 => {
                let y = self.year;
                let leap = y.rem_euclid(4) == 0 && (y.rem_euclid(100) != 0 || y.rem_euclid(400) == 0);
                if leap { 29 } else { 28 }
            }
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    /// Its first second, as a time since the Unix epoch; `None` past what fits.
    pub fn start(&self) -> Option<Duration> {
        days_from_civil(self.year, self.month).and_then(|d| d.checked_mul(86_400)).map(Duration::from_secs)
    }
}

/// The days from 1970-01-01 to the first of `month` in `year`, by Howard Hinnant's
/// `days_from_civil`, for dates on or after the epoch; `None` past what fits.
fn days_from_civil(year: u64, month: u8) -> Option<u64> {
    let m = u64::from(month);
    let y = if m <= 2 { year.checked_sub(1)? } else { year };
    let era = y.checked_div(400)?;
    let yoe = y.checked_sub(era.checked_mul(400)?)?;
    let mp = if m > 2 { m.checked_sub(3)? } else { m.checked_add(9)? };
    let doy = mp.checked_mul(153)?.checked_add(2)?.checked_div(5)?;
    let doe = yoe.checked_mul(365)?.checked_add(yoe / 4)?.checked_sub(yoe / 100)?.checked_add(doy)?;
    era.checked_mul(146_097)?.checked_add(doe)?.checked_sub(719_468)
}

impl fmt::Display for Month {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:02}", self.year, self.month)
    }
}

/// The year and month of a day since 1970-01-01, by Howard Hinnant's `civil_from_days`
/// (<https://howardhinnant.github.io/date_algorithms.html>), for days on or after the epoch.
#[expect(clippy::arithmetic_side_effects, reason = "days ≤ u64::MAX / 86,400 ≈ 2.1e14: every step fits in u64")]
fn civil_month(days: u64) -> Month {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    Month { year, month: u8::try_from(month).unwrap_or(12) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cents_display_as_dollars() {
        assert_eq!(Cents(2500).to_string(), "$25.00");
        assert_eq!(Cents(670).to_string(), "$6.70");
        assert_eq!(Cents(5).to_string(), "$0.05");
    }

    #[test]
    fn cost_rounds_a_started_cent_and_second_up() {
        let s = Size::PERFORMANCE_2X;
        assert_eq!(s.cost(Duration::ZERO), Some(Cents(0)));
        assert_eq!(s.cost(Duration::from_secs(3600)), Some(Cents(9)));
        assert_eq!(s.cost(Duration::from_secs(1)), Some(Cents(1)));
        assert_eq!(s.cost(Duration::from_millis(1)), Some(Cents(1)));
        assert_eq!(Size::PERFORMANCE_8X.cost(Duration::from_mins(30)), Some(Cents(19)));
    }

    #[test]
    fn cost_that_does_not_fit_is_none() {
        let s = Size { name: "huge", cents_per_hour: u64::MAX };
        assert_eq!(s.cost(Duration::from_secs(u64::MAX)), None);
        assert_eq!(s.cost(Duration::from_secs(3600)), Some(Cents(u64::MAX)));
    }

    /// 2027-01-01T00:00:00Z.
    const NEW_YEAR: u64 = 1_798_761_600;
    /// 2024-02-29T12:00:00Z, a leap day.
    const LEAP_DAY_NOON: u64 = 1_709_208_000;

    #[test]
    fn month_of_known_dates() {
        assert_eq!(Month::of(Duration::ZERO), Month { year: 1970, month: 1 });
        assert_eq!(Month::of(Duration::from_secs(NEW_YEAR - 1)), Month { year: 2026, month: 12 });
        assert_eq!(Month::of(Duration::from_secs(NEW_YEAR)), Month { year: 2027, month: 1 });
        assert_eq!(Month::of(Duration::from_secs(LEAP_DAY_NOON)), Month { year: 2024, month: 2 });
        assert_eq!(Month { year: 2027, month: 3 }.to_string(), "2027-03");
    }

    #[test]
    fn months_have_their_days_and_start_at_their_first_second() {
        let days = |year, month| Month { year, month }.days();
        assert_eq!([days(2026, 12), days(2027, 2), days(2027, 4), days(2024, 2), days(2100, 2), days(2000, 2)], [31, 28, 30, 29, 28, 29]);
        assert_eq!(Month { year: 2027, month: 1 }.start(), Some(Duration::from_secs(NEW_YEAR)));
        assert_eq!(Month { year: 1970, month: 1 }.start(), Some(Duration::ZERO));
        assert_eq!(Month { year: u64::MAX, month: 6 }.start(), None);
    }

    #[test]
    fn month_of_the_last_representable_day_does_not_overflow() {
        let m = Month::of(Duration::from_secs(u64::MAX));
        assert!((1..=12).contains(&m.month));
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        #[test]
        fn months_never_go_back_as_days_pass() {
            property(gens::u64_range(0..=u64::MAX / 86_400 - 1), |_cx, day: u64| {
                let a = civil_month(day);
                let b = civil_month(day + 1);
                prop_assert!(a <= b, "day {day} is {a}, the next {b}");
                prop_assert!((1..=12).contains(&a.month), "day {day} is {a}");
                let start = a.start().expect("fits").as_secs() / 86_400;
                prop_assert!(start <= day && day < start + a.days(), "day {day} is in {a}, which starts on day {start}");
            })
            .check();
        }
    }
}
