//! A moment as the app shows it: how long ago (or until), short, in a chip; and the full date
//! and time in the viewer's time zone, on hover (owner, 2026-12-18).

/// How long ago `at` was, as of `now` (both milliseconds since 1970 UTC): "just now", "12 min
/// ago", "3 h ago", "2 d ago", "5 w ago"; a moment ahead reads "in 2 h 40 min".
pub fn ago(now: i64, at: i64) -> String {
    let past = now >= at;
    let mins = now.abs_diff(at) / 60_000;
    let span = match mins {
        0 => return if past { "just now".to_string() } else { "in a moment".to_string() },
        1..=59 => format!("{mins} min"),
        60..=1439 if !past && !mins.is_multiple_of(60) => format!("{} h {} min", mins / 60, mins % 60),
        60..=2879 => format!("{} h", mins / 60),
        2880..=20159 => format!("{} d", mins / 1440),
        _ => format!("{} w", mins / 10_080),
    };
    if past { format!("{span} ago") } else { format!("in {span}") }
}

/// A date and time on the viewer's clock, and that clock's offset from UTC in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub year: i32,
    /// 1–12.
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub offset: i32,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "Dec 17, 2026, 10:36:00 UTC−05:00": the whole moment, to the second, with the offset that
/// says which clock it is on.
pub fn full(c: &Clock) -> String {
    let month = c.month.checked_sub(1).and_then(|m| usize::try_from(m).ok()).and_then(|i| MONTHS.get(i)).copied().unwrap_or("?");
    let zone = if c.offset == 0 {
        "UTC".to_string()
    } else {
        let sign = if c.offset < 0 { '−' } else { '+' };
        let m = c.offset.unsigned_abs() / 60;
        format!("UTC{sign}{:02}:{:02}", m / 60, m % 60)
    };
    format!("{month} {}, {}, {:02}:{:02}:{:02} {zone}", c.day, c.year, c.hour, c.minute, c.second)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_504_120_000;
    const MIN: i64 = 60_000;

    #[test]
    fn a_moment_reads_as_how_long_ago() {
        assert_eq!(ago(NOW, NOW), "just now");
        assert_eq!(ago(NOW, NOW - 30_000), "just now");
        assert_eq!(ago(NOW, NOW - 12 * MIN), "12 min ago");
        assert_eq!(ago(NOW, NOW - 64 * MIN), "1 h ago");
        assert_eq!(ago(NOW, NOW - 26 * 60 * MIN), "26 h ago");
        assert_eq!(ago(NOW, NOW - 2 * 1440 * MIN), "2 d ago");
        assert_eq!(ago(NOW, NOW - 35 * 1440 * MIN), "5 w ago");
        assert_eq!(ago(NOW, NOW + 160 * MIN), "in 2 h 40 min");
        assert_eq!(ago(NOW, NOW + 120 * MIN), "in 2 h");
        assert_eq!(ago(NOW, NOW + 5 * MIN), "in 5 min");
        assert!(ago(i64::MAX, i64::MIN).ends_with(" w ago"));
    }

    #[test]
    fn the_full_moment_names_its_clock() {
        let c = Clock { year: 2026, month: 12, day: 17, hour: 5, minute: 36, second: 0, offset: -5 * 3600 };
        assert_eq!(full(&c), "Dec 17, 2026, 05:36:00 UTC−05:00");
        assert_eq!(full(&Clock { offset: 0, ..c }), "Dec 17, 2026, 05:36:00 UTC");
        assert_eq!(full(&Clock { offset: 19_800, ..c }), "Dec 17, 2026, 05:36:00 UTC+05:30");
        assert_eq!(full(&Clock { month: 0, ..c }), "? 17, 2026, 05:36:00 UTC−05:00");
    }
}
