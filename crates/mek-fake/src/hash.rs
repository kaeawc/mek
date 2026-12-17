//! Derivation: every fact of the universe is a hash of the seed and the coordinates of what it
//! describes, so nothing has to be stored to be asked for again.

/// `SplitMix64`'s finalizer: a bijection on `u64` that mixes every input bit into every output bit.
pub(crate) const fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// A hash of the seed and a path of coordinates.
pub(crate) fn h(seed: u64, parts: &[u64]) -> u64 {
    parts.iter().fold(splitmix(seed), |acc, &p| splitmix(acc ^ splitmix(p)))
}

/// Tags that keep one kind of fact's hashes apart from another's.
pub(crate) mod tag {
    pub(crate) const TENANT: u64 = 1;
    pub(crate) const PERSON: u64 = 2;
    pub(crate) const AGENT: u64 = 3;
    pub(crate) const REPO: u64 = 4;
    pub(crate) const COMMIT: u64 = 5;
    pub(crate) const FILE: u64 = 6;
    pub(crate) const DEPS: u64 = 7;
    pub(crate) const CREW: u64 = 8;
    pub(crate) const OUTSIDER: u64 = 9;
    pub(crate) const SIM: u64 = 10;
    pub(crate) const ACTIVE: u64 = 11;
}

/// `lo..=hi` from a hash.
pub(crate) fn range(x: u64, lo: u32, hi: u32) -> u32 {
    if hi <= lo {
        return lo;
    }
    let span = u64::from(hi - lo) + 1;
    lo + u32::try_from(x % span).expect("x % span <= hi - lo, a u32")
}

/// `[0, 1)` from a hash.
pub(crate) fn unit(x: u64) -> f64 {
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// An index into a list of `len` items.
pub(crate) fn index(x: u64, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    usize::try_from(x % len as u64).expect("x % len < len, a usize")
}

/// An item of a list.
pub(crate) fn pick<T: Copy>(x: u64, items: &[T]) -> T {
    items[index(x, items.len())]
}

/// A non-negative float to whole units, saturating; NaN is 0.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to u64's range first; `as` saturates")]
pub(crate) fn whole(x: f64) -> u64 {
    if x.is_nan() || x <= 0.0 { 0 } else { x.min(u64::MAX as f64) as u64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_separate_paths_and_stay_in_range() {
        assert_ne!(h(1, &[1, 2]), h(1, &[2, 1]));
        assert_ne!(h(1, &[1]), h(2, &[1]));
        assert_eq!(h(9, &[3, 4]), h(9, &[3, 4]));
        for x in 0..1000 {
            let r = range(splitmix(x), 3, 9);
            assert!((3..=9).contains(&r));
            assert!((0.0..1.0).contains(&unit(splitmix(x))));
        }
        assert_eq!(range(5, 7, 7), 7);
        assert_eq!(whole(f64::NAN), 0);
        assert_eq!(whole(-1.0), 0);
        assert_eq!(whole(2.9), 2);
        assert_eq!(whole(1e30), u64::MAX);
    }
}
