//! Which lines of a pushed file an agent wrote: replay the proven edits on the base commit's file, then
//! compare with what was pushed (`label` in `Provenance.lean`).
//!
//! Every line starts as [`Tag::Base`]. A proven edit applies only when the file is exactly what its
//! record says it was before (the hash) and the provider's change turns it into exactly what the record
//! says after; the lines it changed become [`Tag::Agent`]. Anything else, an unproven record, a record
//! that doesn't chain, and whatever differs between the replay and the push, comes in as
//! [`Tag::Unaccounted`]. So a line is the agent's only if a proven call produced it and nothing changed
//! it afterwards (`agent_sound`), and with no proofs no line is (`no_proof_no_agent`).
//!
//! Lines are compared with a longest-common-subsequence match. Past [`MAX_CELLS`] the middle of a pair
//! of files that differ isn't matched and counts as new: wrong only towards unaccounted, never towards
//! the agent.

use crate::proof::{Change, ProvenCall};
use crate::record::Edit;
use crate::{hex, sha256};

/// The largest comparison table, in cells: about 16 MB.
pub const MAX_CELLS: usize = 1 << 22;

/// Who a line is attributed to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    /// The line is in the base commit's file.
    Base,
    /// A proven tool call of this response produced the line.
    Agent { response: String, tool_use_id: String },
    /// Nothing mek can prove: a person, an unproven agent, a tool. Never assumed to be a person.
    Unaccounted,
}

/// One line of the pushed file, with its newline if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub tag: Tag,
}

/// One logged record for this file, in log order, and the call its proof proved.
#[derive(Clone, Copy, Debug)]
pub struct Step<'a> {
    pub edit: &'a Edit,
    pub proven: Option<&'a ProvenCall>,
}

/// How many lines each kind of tag has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub base: usize,
    pub agent: usize,
    pub unaccounted: usize,
}

/// Counts the tags of `lines`.
pub fn count(lines: &[Line]) -> Counts {
    let mut c = Counts::default();
    for l in lines {
        match l.tag {
            Tag::Base => c.base += 1,
            Tag::Agent { .. } => c.agent += 1,
            Tag::Unaccounted => c.unaccounted += 1,
        }
    }
    c
}

/// Labels the lines of `pushed` (the file as pushed; `None` if deleted), replaying `steps` on `base`
/// (the file at the base commit; `None` if it didn't exist).
pub fn label(base: Option<&str>, steps: &[Step<'_>], pushed: Option<&str>) -> Vec<Line> {
    let mut current: Option<String> = base.map(str::to_owned);
    let mut lines = retag(&[], base.unwrap_or(""), &Tag::Base);
    for step in steps {
        let Some(call) = step.proven else { continue };
        if call.tool_use_id != step.edit.tool_use_id || digest(current.as_deref()) != step.edit.before {
            continue;
        }
        let Some(next) = apply(&call.change, current.as_deref()) else { continue };
        if digest(next.as_deref()) != step.edit.after {
            continue;
        }
        let tag = Tag::Agent { response: call.response.clone(), tool_use_id: call.tool_use_id.clone() };
        lines = retag(&lines, next.as_deref().unwrap_or(""), &tag);
        current = next;
    }
    retag(&lines, pushed.unwrap_or(""), &Tag::Unaccounted)
}

fn digest(text: Option<&str>) -> Option<String> {
    text.map(|t| hex(&sha256(t.as_bytes())))
}

/// The file after `change`, `Some(None)` when it deletes it, or `None` when it can't apply: a replace
/// whose `old` isn't there, or is there more than once without `all`.
pub fn apply(change: &Change, text: Option<&str>) -> Option<Option<String>> {
    match change {
        Change::Write { content } => Some(Some(content.clone())),
        Change::Delete => text.map(|_| None),
        Change::Replace { old, new, all } => {
            let text = text?;
            if old.is_empty() {
                return None;
            }
            let n = text.matches(old.as_str()).count();
            if n == 0 || (n > 1 && !all) {
                return None;
            }
            Some(Some(text.replace(old.as_str(), new)))
        }
    }
}

/// The lines of `next`, each keeping its tag in `prev` where it matches a line there and taking
/// `fresh` where it doesn't.
fn retag(prev: &[Line], next: &str, fresh: &Tag) -> Vec<Line> {
    let new: Vec<&str> = next.split_inclusive('\n').collect();
    let old: Vec<&str> = prev.iter().map(|l| l.text.as_str()).collect();
    let matched = lcs(&old, &new);
    new.iter()
        .zip(matched)
        .map(|(text, m)| Line { text: (*text).to_owned(), tag: m.map_or_else(|| fresh.clone(), |i| prev[i].tag.clone()) })
        .collect()
}

/// For each line of `b`, the index of the line of `a` it matches in a longest common subsequence.
fn lcs(a: &[&str], b: &[&str]) -> Vec<Option<usize>> {
    let mut out = vec![None; b.len()];
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    for (i, slot) in out.iter_mut().enumerate().take(prefix) {
        *slot = Some(i);
    }
    let (a_rest, b_rest) = (&a[prefix..], &b[prefix..]);
    let suffix = a_rest.iter().rev().zip(b_rest.iter().rev()).take_while(|(x, y)| x == y).count();
    for k in 1..=suffix {
        out[b.len() - k] = Some(a.len() - k);
    }
    let (am, bm) = (&a_rest[..a_rest.len() - suffix], &b_rest[..b_rest.len() - suffix]);
    let (n, m) = (am.len(), bm.len());
    if n == 0 || m == 0 || (n + 1).saturating_mul(m + 1) > MAX_CELLS {
        return out;
    }
    // table[i][j]: the LCS length of am[i..] and bm[j..].
    let w = m + 1;
    let mut table = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i * w + j] =
                if am[i] == bm[j] { table[(i + 1) * w + j + 1] + 1 } else { table[(i + 1) * w + j].max(table[i * w + j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if am[i] == bm[j] {
            out[prefix + j] = Some(prefix + i);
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
    use super::*;
    use crate::record::tests::edit;

    fn call(id: &str, change: Change) -> ProvenCall {
        ProvenCall { response: format!("msg_{id}"), tool_use_id: id.into(), change }
    }

    fn agent(id: &str) -> Tag {
        Tag::Agent { response: format!("msg_{id}"), tool_use_id: id.into() }
    }

    fn tags(lines: &[Line]) -> Vec<(&str, Tag)> {
        lines.iter().map(|l| (l.text.as_str(), l.tag.clone())).collect()
    }

    #[test]
    fn proven_lines_are_the_agents_and_later_changes_are_unaccounted() {
        let base = "fn a() {}\nfn b() {}\n";
        let after = "fn a() {}\nfn c() {}\nfn b() {}\n";
        let e = edit("src/lib.rs", Some(base), Some(after), "toolu_1");
        let c = call("toolu_1", Change::Replace { old: "fn a() {}\n".into(), new: "fn a() {}\nfn c() {}\n".into(), all: false });
        let pushed = "fn a() {}\nfn c() {}\nfn b() { todo!() }\n";
        let lines = label(Some(base), &[Step { edit: &e, proven: Some(&c) }], Some(pushed));
        assert_eq!(
            tags(&lines),
            vec![("fn a() {}\n", Tag::Base), ("fn c() {}\n", agent("toolu_1")), ("fn b() { todo!() }\n", Tag::Unaccounted)]
        );
        assert_eq!(count(&lines), Counts { base: 1, agent: 1, unaccounted: 1 });
    }

    #[test]
    fn unproven_or_unchained_records_label_nothing() {
        let base = "x\n";
        let e = edit("f", Some(base), Some("x\ny\n"), "toolu_1");
        let c = call("toolu_1", Change::Write { content: "x\ny\n".into() });
        let unproven = label(Some(base), &[Step { edit: &e, proven: None }], Some("x\ny\n"));
        assert_eq!(count(&unproven), Counts { base: 1, agent: 0, unaccounted: 1 });
        // The record claims a `before` the file never had: a human edit in between broke the chain.
        let stale = edit("f", Some("other\n"), Some("x\ny\n"), "toolu_1");
        let broken = label(Some(base), &[Step { edit: &stale, proven: Some(&c) }], Some("x\ny\n"));
        assert_eq!(count(&broken).agent, 0);
        // The proof is for a different change than the record's `after`.
        let lying = edit("f", Some(base), Some("x\nz\n"), "toolu_1");
        assert_eq!(count(&label(Some(base), &[Step { edit: &lying, proven: Some(&c) }], Some("x\nz\n"))).agent, 0);
        // A proof for another call.
        let other = call("toolu_2", Change::Write { content: "x\ny\n".into() });
        assert_eq!(count(&label(Some(base), &[Step { edit: &e, proven: Some(&other) }], Some("x\ny\n"))).agent, 0);
    }

    #[test]
    fn new_and_deleted_files() {
        let e = edit("new.rs", None, Some("a\nb"), "toolu_1");
        let c = call("toolu_1", Change::Write { content: "a\nb".into() });
        let lines = label(None, &[Step { edit: &e, proven: Some(&c) }], Some("a\nb"));
        assert_eq!(tags(&lines), vec![("a\n", agent("toolu_1")), ("b", agent("toolu_1"))]);
        assert_eq!(label(Some("a\n"), &[], None), Vec::<Line>::new());
        assert_eq!(apply(&Change::Delete, None), None);
        assert_eq!(apply(&Change::Replace { old: "a".into(), new: "b".into(), all: false }, Some("aa")), None);
        assert_eq!(apply(&Change::Replace { old: "a".into(), new: "b".into(), all: true }, Some("aa")), Some(Some("bb".into())));
        assert_eq!(apply(&Change::Replace { old: String::new(), new: "b".into(), all: true }, Some("aa")), None);
    }

    mod props {
        use super::*;
        use tear_pbt::prelude::*;
        use tear_pbt::property;

        fn text() -> Gen<String> {
            gens::vec(gens::u8_range(0..=4), 0..=12).map(|ls| ls.iter().map(|l| format!("line {l}\n")).collect::<String>())
        }

        /// The labels cover the pushed file exactly; with no proof no line is the agent's
        /// (`no_proof_no_agent`); when every edit is proven and the push is the replay, no line is
        /// unaccounted (`honest_all_accounted`); and an agent line is a line the proven call produced.
        #[test]
        fn labels_keep_the_lean_theorems() {
            property(
                (text(), gens::vec(text(), 0..=4), text(), gens::u8_range(0..=2)),
                |cx, (base, writes, tail, mode): (String, Vec<String>, String, u8)| {
                    let mut edits = Vec::new();
                    let mut calls = Vec::new();
                    let mut prev = base.clone();
                    for (i, w) in writes.iter().enumerate() {
                        let id = format!("toolu_{i}");
                        edits.push(edit("f", Some(&prev), Some(w), &id));
                        calls.push(call(&id, Change::Write { content: w.clone() }));
                        prev = w.clone();
                    }
                    let honest_push = prev.clone();
                    let pushed = if mode == 2 { format!("{honest_push}{tail}") } else { honest_push.clone() };
                    let steps: Vec<Step<'_>> =
                        edits.iter().zip(&calls).map(|(e, c)| Step { edit: e, proven: (mode != 0).then_some(c) }).collect();
                    let lines = label(Some(&base), &steps, Some(&pushed));
                    prop_assert_eq!(lines.iter().map(|l| l.text.as_str()).collect::<String>(), pushed.clone());
                    let c = count(&lines);
                    match mode {
                        0 => prop_assert_eq!(c.agent, 0),
                        1 => prop_assert_eq!(c.unaccounted, 0),
                        _ => {}
                    }
                    for l in &lines {
                        if let Tag::Agent { tool_use_id, .. } = &l.tag {
                            cx.collect("an agent line");
                            let i: usize = tool_use_id.trim_start_matches("toolu_").parse().expect("ours");
                            prop_assert!(writes[i].split_inclusive('\n').any(|x| x == l.text));
                        }
                    }
                },
            )
            .cover("an agent line", 30.0)
            .check();
        }
    }
}
