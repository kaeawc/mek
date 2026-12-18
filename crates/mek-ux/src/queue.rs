//! A repository's Checks page and `mek queue list`: is main green, and if not which merge broke
//! it, what fails and who is on it, asked first; then the queue in the order changes will land,
//! each saying why it is where it is (PRODUCT.md, "Across a repository: main, then the queue").

/// Why main is red: the merge that broke it and the check that fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken {
    /// The merged change that broke it.
    pub by: u32,
    /// The check that fails.
    pub check: &'static str,
    /// Who is fixing it and with which change, if anyone is.
    pub fix: Option<(&'static str, u32)>,
}

/// One entry of the queue, in landing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// What lands: a change or a batch of changes.
    pub what: &'static str,
    /// Its checks are running now.
    pub running: bool,
    /// Why it is where it is: "lands first: it fixes main", "waits on review".
    pub why: &'static str,
}

/// The question the page asks first.
pub fn question(main: Option<Broken>, queue: &[Entry]) -> String {
    match main {
        Some(Broken { by, check, fix: Some((who, change)) }) => {
            format!("Main is red since #{by} ({check}); {who}'s #{change} fixes it.")
        }
        Some(Broken { by, check, fix: None }) => format!("Main is red since #{by} ({check}) and nobody is on it."),
        None => match queue.len() {
            0 => "Main is green and the queue is empty.".to_string(),
            1 => "Main is green; 1 change is in the queue.".to_string(),
            n => format!("Main is green; {n} are in the queue."),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: &[Entry] = &[
        Entry { what: "#417", running: true, why: "lands first: it fixes main" },
        Entry { what: "#412", running: false, why: "waits on review" },
    ];

    #[test]
    fn red_main_names_the_merge_the_check_and_the_fix() {
        let b = Broken { by: 409, check: "lint", fix: Some(("waaagh-ops", 417)) };
        assert_eq!(question(Some(b), Q), "Main is red since #409 (lint); waaagh-ops's #417 fixes it.");
        assert_eq!(question(Some(Broken { fix: None, ..b }), Q), "Main is red since #409 (lint) and nobody is on it.");
    }

    #[test]
    fn green_main_counts_the_queue() {
        assert_eq!(question(None, Q), "Main is green; 2 are in the queue.");
        assert_eq!(question(None, &Q[..1]), "Main is green; 1 change is in the queue.");
        assert_eq!(question(None, &[]), "Main is green and the queue is empty.");
    }
}
