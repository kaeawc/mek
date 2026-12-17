//! Which lines of one version of a file match lines of the next: the core of `label.rs`'s replay, over
//! line ids (equal ids for equal lines), in the subset of Rust that Aeneas translates to Lean. Its
//! properties are proved on that translation (docs/verification/provenance-aeneas).
//!
//! It uses nothing outside `core` and `alloc`, no iterators and no closures: Aeneas translates loops,
//! slices and `Vec`, and `charon rustc` extracts this file on its own.

/// For each line of `b`, the index of the line of `a` it matches in a common subsequence: the common
/// prefix and suffix, then a longest common subsequence of the middle when its table has at most
/// `max_cells` cells, else no match in the middle. A match is always between equal ids and the matched
/// indices increase, whatever the table holds.
pub fn matches(a: &[u32], b: &[u32], max_cells: usize) -> Vec<Option<usize>> {
    let mut out = Vec::new();
    while out.len() < b.len() {
        out.push(None);
    }
    let mut p = 0;
    while p < a.len() && p < b.len() && a[p] == b[p] {
        out[p] = Some(p);
        p += 1;
    }
    let mut s = 0;
    while s < a.len() - p && s < b.len() - p && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        out[b.len() - 1 - s] = Some(a.len() - 1 - s);
        s += 1;
    }
    let n = a.len() - p - s;
    let m = b.len() - p - s;
    if n == 0 || m == 0 {
        return out;
    }
    let w = m + 1;
    let Some(cells) = (n + 1).checked_mul(w) else {
        return out;
    };
    if cells > max_cells {
        return out;
    }
    // table[i * w + j]: the length of a longest common subsequence of a[p + i..p + n] and
    // b[p + j..p + m], at most `n`.
    let mut table = vec![0usize; cells];
    let mut i = n;
    while i > 0 {
        i -= 1;
        let mut j = m;
        while j > 0 {
            j -= 1;
            let v = if a[p + i] == b[p + j] {
                table[(i + 1) * w + j + 1].saturating_add(1)
            } else {
                let down = table[(i + 1) * w + j];
                let right = table[i * w + j + 1];
                if down >= right { down } else { right }
            };
            table[i * w + j] = v;
        }
    }
    let mut i = 0;
    let mut j = 0;
    while i < n && j < m {
        if a[p + i] == b[p + j] {
            out[p + j] = Some(p + i);
            i += 1;
            j += 1;
        } else if table[(i + 1) * w + j] >= table[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn matches_the_prefix_suffix_and_middle() {
        assert_eq!(matches(&[1, 2, 3], &[1, 2, 3], 0), vec![Some(0), Some(1), Some(2)]);
        assert_eq!(matches(&[1, 5, 6, 2], &[1, 6, 7, 2], 100), vec![Some(0), Some(2), None, Some(3)]);
        // Past the cell limit the middle isn't matched.
        assert_eq!(matches(&[1, 5, 6, 2], &[1, 6, 7, 2], 5), vec![Some(0), None, None, Some(3)]);
        assert_eq!(matches(&[], &[4], 100), vec![None]);
    }
}
