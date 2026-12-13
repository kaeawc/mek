//! The little of calendars that CI needs: GitHub's timestamps in, "14:05 UTC" and "3m" out.

/// Seconds since the Unix epoch of `2026-12-13T14:05:09Z`, the one form GitHub writes.
pub(crate) fn unix(text: &str) -> Option<u64> {
    let (date, clock) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(str::parse::<u64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let mut clock = clock.splitn(3, ':').map(str::parse::<u64>);
    let (hour, minute, second) = (clock.next()?.ok()?, clock.next()?.ok()?, clock.next()?.ok()?);
    let valid =
        (1970..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) && hour < 24 && minute < 60 && second <= 60;
    if !valid {
        return None;
    }
    // Years start in March, so that the leap day is the last one.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    // Days from 0000-03-01 to 1970-01-01.
    Some((days.checked_sub(719_468)? * 24 + hour) * 3600 + minute * 60 + second)
}

/// The time of day, as `14:05 UTC`.
pub(crate) fn utc(unix: u64) -> String {
    let day = unix % 86_400;
    format!("{:02}:{:02} UTC", day / 3600, day / 60 % 60)
}

/// A number of seconds in its largest unit: `45s`, `3m`, `5h`, `12d`.
pub(crate) fn span(seconds: u64) -> String {
    match seconds {
        0..=89 => format!("{seconds}s"),
        90..=5_399 => format!("{}m", (seconds + 30) / 60),
        5_400..=172_799 => format!("{}h", (seconds + 1_800) / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_become_seconds() {
        for (text, seconds) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00Z", 951_825_600),
            ("2024-12-31T23:59:59Z", 1_735_689_599),
            ("2026-12-13T14:05:09Z", 1_797_170_709),
        ] {
            assert_eq!(unix(text), Some(seconds), "{text}");
        }
        for bad in
            ["", "now", "2026-12-13", "2026-13-01T00:00:00Z", "0000-01-01T00:00:00Z", "2026-12-13T24:00:00Z", "1970-01-01T00:00:00+1"]
        {
            assert_eq!(unix(bad), None, "{bad}");
        }
    }

    #[test]
    fn spans_use_one_unit() {
        for (seconds, text) in [(0, "0s"), (89, "89s"), (90, "2m"), (3600, "60m"), (5400, "2h"), (172_800, "2d")] {
            assert_eq!(span(seconds), text);
        }
        assert_eq!(utc(1_797_170_709), "14:05 UTC");
    }
}
