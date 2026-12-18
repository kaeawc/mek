//! Whether the month fits its spend limit, in a sentence: Billing opens on it (PRODUCT.md,
//! "Billing opens on whether the month fits its limit"), and `mek billing view` will give the
//! same sentence in its `fits` field once it is served. Amounts are in cents, so nothing rounds twice.

/// Where the month's forecast lands against the limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fits {
    /// Under the limit and under the point where billing admins are told.
    Under,
    /// Under the limit, but the forecast passes the point where billing admins are told: they
    /// will hear before the month ends.
    Near,
    /// At or over the limit: new jobs would queue before the month ends.
    Over,
}

/// The month so far, as the server reports it, every amount in cents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub spent: u64,
    /// What the month comes to at the current pace.
    pub forecast: u64,
    pub limit: u64,
    /// Billing admins are told when spend reaches this (and again at the limit).
    pub warn_at: u64,
}

impl Month {
    pub fn fits(&self) -> Fits {
        fits(self.forecast, self.limit, self.warn_at)
    }

    /// The forecast with `extra` more, as a raise request asks: what the month would come to.
    #[must_use]
    pub fn with(&self, extra: u64) -> Month {
        Month { forecast: self.forecast.saturating_add(extra), ..*self }
    }

    /// The sentence Billing opens on: "You'll spend about $21.40, under the $25 limit."
    pub fn sentence(&self) -> String {
        capital(&self.clause())
    }

    /// The same, to follow other words: "you'll spend about $21.40, under the $25 limit."
    pub fn clause(&self) -> String {
        let (f, l) = (dollars(self.forecast), dollars(self.limit));
        match self.fits() {
            Fits::Under | Fits::Near => format!("you'll spend about {f}, under the {l} limit."),
            Fits::Over if self.forecast == self.limit => format!("you'll reach the {l} limit."),
            Fits::Over => format!("you'll spend about {f}, over the {l} limit."),
        }
    }

    /// The one question, in one sentence, when someone asks to raise the limit to `to` cents: the
    /// forecast, then the ask. "With about $21.40 of $25 forecast, raise the limit to $40?"
    pub fn raise_question(&self, to: u64) -> String {
        let (f, l, t) = (dollars(self.forecast), dollars(self.limit), dollars(to));
        match self.fits() {
            Fits::Over => format!("Forecast about {f}, over {l}: raise the limit to {t}?"),
            Fits::Under | Fits::Near => format!("With about {f} of {l} forecast, raise the limit to {t}?"),
        }
    }

    /// `cents` as a share of the limit, 0 to 1, for a meter's width. A limit of 0 is full.
    pub fn share(&self, cents: u64) -> f32 {
        let per_mille = if self.limit == 0 { 1000 } else { u128::from(cents.min(self.limit)) * 1000 / u128::from(self.limit) };
        f32::from(u16::try_from(per_mille).unwrap_or(1000)) / 1000.0
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn fits(forecast: u64, limit: u64, warn_at: u64) -> Fits {
    if forecast >= limit {
        Fits::Over
    } else if forecast >= warn_at {
        Fits::Near
    } else {
        Fits::Under
    }
}

/// Cents as dollars: whole dollars bare ("$25"), the rest with cents ("$21.40").
pub fn dollars(cents: u64) -> String {
    let (d, c) = (cents / 100, cents % 100);
    let d = group(d);
    if c == 0 { format!("${d}") } else { format!("${d}.{c:02}") }
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEC: Month = Month { spent: 1482, forecast: 2140, limit: 2500, warn_at: 2000 };

    #[test]
    fn the_month_says_where_it_lands() {
        assert_eq!(DEC.fits(), Fits::Near);
        assert_eq!(DEC.sentence(), "You'll spend about $21.40, under the $25 limit.");
        assert_eq!(Month { forecast: 1200, ..DEC }.fits(), Fits::Under);
        assert_eq!(DEC.with(900).fits(), Fits::Over);
        assert_eq!(DEC.with(900).sentence(), "You'll spend about $30.40, over the $25 limit.");
        assert_eq!(DEC.with(360).sentence(), "You'll reach the $25 limit.");
        assert_eq!(DEC.with(900).clause(), "you'll spend about $30.40, over the $25 limit.");
        assert_eq!(DEC.raise_question(4000), "With about $21.40 of $25 forecast, raise the limit to $40?");
        assert_eq!(DEC.with(900).raise_question(4000), "Forecast about $30.40, over $25: raise the limit to $40?");
    }

    #[test]
    fn dollars_read_as_people_write_them() {
        assert_eq!(dollars(0), "$0");
        assert_eq!(dollars(5), "$0.05");
        assert_eq!(dollars(2500), "$25");
        assert_eq!(dollars(381_000), "$3,810");
        assert_eq!(dollars(123_456_789), "$1,234,567.89");
        assert_eq!(DEC.with(u64::MAX).forecast, u64::MAX);
    }

    #[test]
    fn a_share_of_the_limit_stays_between_none_and_all() {
        assert!((DEC.share(0) - 0.0).abs() < f32::EPSILON);
        assert!((DEC.share(1250) - 0.5).abs() < f32::EPSILON);
        assert!((DEC.share(2500) - 1.0).abs() < f32::EPSILON);
        assert!((DEC.share(u64::MAX) - 1.0).abs() < f32::EPSILON);
        let big = Month { limit: 10_000_000, ..DEC };
        assert!((big.share(5_000_000) - 0.5).abs() < f32::EPSILON);
        assert!((Month { limit: 0, ..DEC }.share(0) - 1.0).abs() < f32::EPSILON);
    }
}
