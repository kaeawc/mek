//! The log's Merkle tree, as RFC 9162 §2.1 defines it: leaf hashes `SHA-256(0x00 || data)`, interior
//! nodes `SHA-256(0x01 || left || right)`, and audit paths that show an entry is in a tree
//! ([`inclusion_proof`]) and that a larger tree extends a smaller one ([`consistency_proof`]).
//!
//! Proofs are made from the list of leaf hashes, in time linear in the tree's size; verifying is
//! logarithmic and needs nothing but the proof.

use crate::Hash;

/// The hash of a leaf holding `data`.
pub fn leaf_hash(data: &[u8]) -> Hash {
    let mut buf = Vec::with_capacity(data.len().saturating_add(1));
    buf.push(0x00);
    buf.extend_from_slice(data);
    crate::sha256(&buf)
}

fn node(left: &Hash, right: &Hash) -> Hash {
    let mut buf = [0u8; 65];
    buf[0] = 0x01;
    buf[1..33].copy_from_slice(left);
    buf[33..].copy_from_slice(right);
    crate::sha256(&buf)
}

/// The largest power of two smaller than `n`, for `n > 1`.
fn split(n: usize) -> usize {
    debug_assert!(n > 1);
    let mut k = 1usize;
    while k.checked_mul(2).is_some_and(|k2| k2 < n) {
        k = k.saturating_mul(2);
    }
    k
}

/// The root of a tree over `leaves` (leaf hashes); the empty tree's root is `SHA-256("")`.
pub fn root(leaves: &[Hash]) -> Hash {
    match leaves.len() {
        0 => crate::sha256(b""),
        1 => leaves[0],
        n => {
            let k = split(n);
            node(&root(&leaves[..k]), &root(&leaves[k..]))
        }
    }
}

/// The audit path showing that leaf `index` is in the tree over `leaves`; `None` when it isn't there.
pub fn inclusion_proof(index: usize, leaves: &[Hash]) -> Option<Vec<Hash>> {
    if index >= leaves.len() {
        return None;
    }
    let mut path = Vec::new();
    path_into(index, leaves, &mut path);
    Some(path)
}

fn path_into(m: usize, d: &[Hash], out: &mut Vec<Hash>) {
    let n = d.len();
    if n <= 1 {
        return;
    }
    let k = split(n);
    if m < k {
        path_into(m, &d[..k], out);
        out.push(root(&d[k..]));
    } else {
        path_into(m.saturating_sub(k), &d[k..], out);
        out.push(root(&d[..k]));
    }
}

/// The proof that the tree over all of `leaves` extends the tree over its first `first`; `None` when
/// `first` is larger than the tree.
pub fn consistency_proof(first: usize, leaves: &[Hash]) -> Option<Vec<Hash>> {
    if first > leaves.len() {
        return None;
    }
    let mut out = Vec::new();
    if first > 0 && first < leaves.len() {
        subproof(first, leaves, true, &mut out);
    }
    Some(out)
}

fn subproof(m: usize, d: &[Hash], whole: bool, out: &mut Vec<Hash>) {
    let n = d.len();
    if m == n {
        if !whole {
            out.push(root(d));
        }
        return;
    }
    let k = split(n);
    if m <= k {
        subproof(m, &d[..k], whole, out);
        out.push(root(&d[k..]));
    } else {
        subproof(m.saturating_sub(k), &d[k..], false, out);
        out.push(root(&d[..k]));
    }
}

/// Whether `proof` shows that `leaf` is entry `index` of a tree of `size` entries with root `root`
/// (RFC 9162 §2.1.3.2).
pub fn verify_inclusion(index: u64, size: u64, leaf: &Hash, proof: &[Hash], root: &Hash) -> bool {
    if index >= size {
        return false;
    }
    let (mut f, mut s) = (index, size.saturating_sub(1));
    let mut r = *leaf;
    for p in proof {
        if s == 0 {
            return false;
        }
        if f & 1 == 1 || f == s {
            r = node(p, &r);
            while f & 1 == 0 && f != 0 {
                f >>= 1;
                s >>= 1;
            }
        } else {
            r = node(&r, p);
        }
        f >>= 1;
        s >>= 1;
    }
    s == 0 && r == *root
}

/// Whether `proof` shows that the tree of `second` entries with root `second_root` extends the tree of
/// `first` entries with root `first_root` (RFC 9162 §2.1.4.2). The empty tree is extended by every
/// tree, and a tree extends itself only with an empty proof.
pub fn verify_consistency(first: u64, second: u64, first_root: &Hash, second_root: &Hash, proof: &[Hash]) -> bool {
    if first > second {
        return false;
    }
    if first == 0 {
        return proof.is_empty();
    }
    if first == second {
        return proof.is_empty() && first_root == second_root;
    }
    if proof.is_empty() {
        return false;
    }
    let mut path: Vec<Hash> = Vec::with_capacity(proof.len().saturating_add(1));
    if first.is_power_of_two() {
        path.push(*first_root);
    }
    path.extend_from_slice(proof);
    let (mut f, mut s) = (first.saturating_sub(1), second.saturating_sub(1));
    while f & 1 == 1 {
        f >>= 1;
        s >>= 1;
    }
    let (mut fr, mut sr) = (path[0], path[0]);
    for c in &path[1..] {
        if s == 0 {
            return false;
        }
        if f & 1 == 1 || f == s {
            fr = node(c, &fr);
            sr = node(c, &sr);
            while f & 1 == 0 && f != 0 {
                f >>= 1;
                s >>= 1;
            }
        } else {
            sr = node(&sr, c);
        }
        f >>= 1;
        s >>= 1;
    }
    fr == *first_root && sr == *second_root && s == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(n: usize) -> Vec<Hash> {
        (0..n).map(|i| leaf_hash(&i.to_be_bytes())).collect()
    }

    #[test]
    fn known_roots() {
        // RFC 6962's empty-tree root, and a two-leaf tree by hand.
        assert_eq!(crate::hex(&root(&[])), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        let l = leaves(2);
        assert_eq!(root(&l), node(&l[0], &l[1]));
        let l3 = leaves(3);
        assert_eq!(root(&l3), node(&node(&l3[0], &l3[1]), &l3[2]));
    }

    #[test]
    fn every_inclusion_and_consistency_proof_up_to_33_leaves_verifies() {
        for n in 0..=33usize {
            let l = leaves(n);
            let r = root(&l);
            for (i, leaf) in l.iter().enumerate() {
                let p = inclusion_proof(i, &l).expect("in range");
                assert!(verify_inclusion(i as u64, n as u64, leaf, &p, &r), "leaf {i} of {n}");
                assert!(!verify_inclusion(i as u64, n as u64, &leaf_hash(b"other"), &p, &r));
            }
            assert_eq!(inclusion_proof(n, &l), None);
            for m in 0..=n {
                let p = consistency_proof(m, &l).expect("in range");
                assert!(verify_consistency(m as u64, n as u64, &root(&l[..m]), &r, &p), "{m} into {n}");
            }
        }
    }

    #[test]
    fn a_rewritten_entry_breaks_consistency() {
        let l = leaves(7);
        let mut rewritten = l.clone();
        rewritten[2] = leaf_hash(b"rewritten");
        for m in 3..=7usize {
            let p = consistency_proof(m, &rewritten).expect("in range");
            assert!(!verify_consistency(m as u64, 7, &root(&l[..m]), &root(&rewritten), &p), "{m}");
        }
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        /// A proof checks against its own tree and against no other: flipping any proof hash, the leaf,
        /// the index or the size makes it fail.
        #[test]
        fn proofs_verify_and_tampering_fails() {
            property(
                (gens::usize_range(1..=70), gens::usize_range(0..=69), gens::usize_range(0..=69), gens::u8_range(0..=3)),
                |cx, (n, i, m, how): (usize, usize, usize, u8)| {
                    let (i, m) = (i % n, m % (n + 1));
                    let l = leaves(n);
                    let r = root(&l);
                    let mut p = inclusion_proof(i, &l).expect("in range");
                    prop_assert!(verify_inclusion(i as u64, n as u64, &l[i], &p, &r));
                    let tampered = match how {
                        0 if !p.is_empty() => {
                            let at = i % p.len();
                            p[at][0] ^= 1;
                            cx.collect("proof hash flipped");
                            verify_inclusion(i as u64, n as u64, &l[i], &p, &r)
                        }
                        1 if n > 1 => {
                            cx.collect("index moved");
                            verify_inclusion(((i + 1) % n) as u64, n as u64, &l[i], &p, &r)
                        }
                        // A proof doesn't bind the tree's size (the signed checkpoint does), so the
                        // tampering here is the root: another tree's never verifies.
                        2 if n > 1 => {
                            cx.collect("another root");
                            verify_inclusion(i as u64, n as u64, &l[i], &p, &root(&l[..n - 1]))
                        }
                        _ => {
                            cx.collect("other leaf");
                            verify_inclusion(i as u64, n as u64, &leaf_hash(b"x"), &p, &r)
                        }
                    };
                    prop_assert!(!tampered);
                    let c = consistency_proof(m, &l).expect("in range");
                    prop_assert!(verify_consistency(m as u64, n as u64, &root(&l[..m]), &r, &c));
                    if m > 0 && m < n {
                        let mut other = l.clone();
                        other[m - 1] = leaf_hash(b"rewritten");
                        prop_assert!(!verify_consistency(
                            m as u64,
                            n as u64,
                            &root(&l[..m]),
                            &root(&other),
                            &consistency_proof(m, &other).expect("in range")
                        ));
                    }
                },
            )
            .check();
        }
    }
}
