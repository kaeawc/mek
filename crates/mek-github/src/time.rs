//! Timestamps GitHub sends and takes, and wall-clock milliseconds from mek's clock.

use mek_core::clock::Clock;

/// A wall-clock moment in milliseconds since the Unix epoch, as mek's clock measures it. A clock
/// past the year 2262 saturates: fine for a timestamp that only ever enters a duration.
pub(crate) fn unix_ms(clock: &dyn Clock) -> i64 {
    i64::try_from(clock.unix().as_millis()).unwrap_or(i64::MAX)
}

/// Parses `pull_request.updated_at` — RFC 3339 like `2026-12-15T18:20:00Z`, with an optional
/// fraction and offset — to milliseconds since the Unix epoch. `None` for anything else: a delivery
/// whose timestamp mek can't read still works, just with no push time. Checked math throughout, so
/// no bytes can panic it.
pub(crate) fn rfc3339_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let number = |at: usize, len: usize| -> Option<i64> {
        let digits = text.get(at..at.checked_add(len)?)?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<i64>().ok()
    };
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let year = number(0, 4)?;
    let month = number(5, 2)?;
    let day = number(8, 2)?;
    let hour = number(11, 2)?;
    let minute = number(14, 2)?;
    let second = number(17, 2)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut at = 19usize;
    let mut millis = 0i64;
    if bytes.get(at) == Some(&b'.') {
        at = at.checked_add(1)?;
        let mut scale = 100i64;
        let mut any = false;
        while let Some(digit) = bytes.get(at).and_then(|b| b.checked_sub(b'0')).filter(|digit| *digit < 10) {
            any = true;
            if scale > 0 {
                millis = millis.checked_add(i64::from(digit).checked_mul(scale)?)?;
                scale /= 10;
            }
            at = at.checked_add(1)?;
        }
        if !any {
            return None;
        }
    }
    let offset = match bytes.get(at) {
        Some(b'Z' | b'z') => {
            at = at.checked_add(1)?;
            0i64
        }
        Some(b'+' | b'-') => {
            let sign = if bytes.get(at) == Some(&b'+') { 1i64 } else { -1i64 };
            at = at.checked_add(1)?;
            let hours = number(at, 2)?;
            at = at.checked_add(2)?;
            if bytes.get(at) != Some(&b':') {
                return None;
            }
            at = at.checked_add(1)?;
            let minutes = number(at, 2)?;
            at = at.checked_add(2)?;
            sign.checked_mul(hours.checked_mul(3_600)?.checked_add(minutes.checked_mul(60)?)?)?
        }
        _ => return None,
    };
    if at != bytes.len() {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    days.checked_mul(86_400)?
        .checked_add(hour.checked_mul(3_600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)?
        .checked_sub(offset)?
        .checked_mul(1_000)?
        .checked_add(millis)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm), with checked math.
fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let year = year.checked_sub(i64::from(month <= 2))?;
    let era = year.div_euclid(400);
    let yoe = year.checked_sub(era.checked_mul(400)?)?;
    let mp = if month > 2 { month.checked_sub(3)? } else { month.checked_add(9)? };
    let doy = mp.checked_mul(153)?.checked_add(2)?.checked_div(5)?.checked_add(day)?.checked_sub(1)?;
    let doe = yoe.checked_mul(365)?.checked_add(yoe.checked_div(4)?)?.checked_sub(yoe.checked_div(100)?)?.checked_add(doy)?;
    era.checked_mul(146_097)?.checked_add(doe)?.checked_sub(719_468)
}

/// `ms` since the Unix epoch as RFC 3339 in UTC with milliseconds, like `2026-12-15T18:20:00.000Z`: what GitHub
/// takes for a check's `started_at` and `completed_at`. `None` before 1970 or after the year 9999.
pub(crate) fn rfc3339(ms: i64) -> Option<String> {
    if ms < 0 {
        return None;
    }
    let (days, in_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (year, month, day) = civil_from_days(days)?;
    if year > 9999 {
        return None;
    }
    let (hour, minute, second, millis) = (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1_000 % 60, in_day % 1_000);
    Some(format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"))
}

/// The civil date of a day since 1970-01-01 (Howard Hinnant's algorithm), with checked math.
fn civil_from_days(days: i64) -> Option<(i64, i64, i64)> {
    let z = days.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let doe = z.checked_sub(era.checked_mul(146_097)?)?;
    let yoe = doe.checked_sub(doe / 1_460)?.checked_add(doe / 36_524)?.checked_sub(doe / 146_096)? / 365;
    let doy = doe.checked_sub(yoe.checked_mul(365)?.checked_add(yoe / 4)?.checked_sub(yoe / 100)?)?;
    let mp = doy.checked_mul(5)?.checked_add(2)? / 153;
    let day = doy.checked_sub(mp.checked_mul(153)?.checked_add(2)? / 5)?.checked_add(1)?;
    let month = if mp < 10 { mp.checked_add(3)? } else { mp.checked_sub(9)? };
    let year = yoe.checked_add(era.checked_mul(400)?)?.checked_add(i64::from(month <= 2))?;
    Some((year, month, day))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_github_sends() {
        // 2023-11-14T22:13:20Z is 1_700_000_000 seconds, the fake clock's default.
        assert_eq!(rfc3339_ms("2023-11-14T22:13:20Z"), Some(1_700_000_000_000));
        assert_eq!(rfc3339_ms("2026-12-15T18:20:00Z"), Some(1_797_358_800_000));
        // A fraction and an offset move it the same way.
        assert_eq!(rfc3339_ms("2023-11-14T22:13:20.123Z"), Some(1_700_000_000_123));
        assert_eq!(rfc3339_ms("2023-11-14T23:13:20+01:00"), Some(1_700_000_000_000));
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
    }

    /// What mek sends reads back as the same moment, on days around leap years and month ends too.
    #[test]
    fn writes_what_github_takes() {
        assert_eq!(rfc3339(1_700_000_000_123).as_deref(), Some("2023-11-14T22:13:20.123Z"));
        assert_eq!(rfc3339(0).as_deref(), Some("1970-01-01T00:00:00.000Z"));
        assert_eq!(rfc3339(-1), None);
        assert_eq!(rfc3339(253_402_300_800_000), None, "the year 10000");
        for text in ["2024-02-29T23:59:59.999Z", "2000-03-01T00:00:00.000Z", "2100-12-31T12:00:00.000Z", "2026-12-19T05:05:33.000Z"] {
            let ms = rfc3339_ms(text).expect("a time");
            assert_eq!(rfc3339(ms).as_deref(), Some(text));
        }
        for ms in (0..400 * 366).map(|day| day * 86_400_000 + 3_723_004) {
            assert_eq!(rfc3339(ms).and_then(|text| rfc3339_ms(&text)), Some(ms), "{ms}");
        }
    }

    #[test]
    fn refuses_what_isnt_a_timestamp() {
        for bad in [
            "",
            "2023-11-14",
            "2023-11-14T22:13:20",
            "2023-11-14T22:13:20+0100",
            "2023-13-14T22:13:20Z",
            "2023-11-32T22:13:20Z",
            "2023-11-14T25:13:20Z",
            "2023-11-14T22:61:20Z",
            "2023-11-14T22:13:61Z",
            "2023-11-14T22:13:20.",
            "2023-11-14 22:13:20Z",
            "2023-11-14T22:13:20Z ",
            "not a time",
        ] {
            assert_eq!(rfc3339_ms(bad), None, "{bad}");
        }
    }
}
