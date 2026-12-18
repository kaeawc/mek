//! A change's Checks page: what fails, and whether it is this change's fault, asked first. A job
//! that fails the same way on main is main's to fix, and the page names the change that fixes it;
//! one that fails only here is this change's (PRODUCT.md, "A change's failure says whose it
//! is").

/// A failing job of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failing {
    /// The job's name.
    pub job: &'static str,
    /// The line it points to: "src/billing/period.rs:41".
    pub at: &'static str,
    /// Main fails the same job the same way: since which merge, and the change that fixes it, if any.
    pub on_main: Option<(u32, Option<u32>)>,
}

/// The question the page asks first. `running` counts the jobs still going.
pub fn question(failing: &[Failing], running: usize) -> String {
    match failing {
        [] => match running {
            0 => "Every check passes.".to_string(),
            1 => "Nothing fails; 1 job is still running.".to_string(),
            n => format!("Nothing fails; {n} jobs are still running."),
        },
        [Failing { job, on_main: Some((_, Some(fix))), .. }] => format!("{job} fails as it does on main; #{fix} fixes it."),
        [Failing { job, on_main: Some((by, None)), .. }] => format!("{job} fails as on main since #{by}; nobody fixes it."),
        [Failing { job, on_main: None, .. }] => format!("{job} fails here and passes on main."),
        many => {
            let main = many.iter().filter(|f| f.on_main.is_some()).count();
            match main {
                0 => format!("{} jobs fail here and pass on main.", many.len()),
                m if m == many.len() => format!("{} jobs fail, all as they do on main.", many.len()),
                1 => format!("{} jobs fail; 1 fails on main too.", many.len()),
                m => format!("{} jobs fail; {m} fail on main too.", many.len()),
            }
        }
    }
}

/// Whose failure it is, for the card under the question: "not this change" when main fails the
/// same, else "this change".
pub fn cause(f: &Failing) -> &'static str {
    if f.on_main.is_some() { "not this change" } else { "this change" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINT: Failing = Failing { job: "lint", at: "src/billing/period.rs:41", on_main: Some((409, Some(417))) };

    #[test]
    fn a_failure_main_shares_names_the_fix_and_is_not_this_changes() {
        assert_eq!(question(&[LINT], 1), "lint fails as it does on main; #417 fixes it.");
        assert_eq!(cause(&LINT), "not this change");
        let alone = Failing { on_main: Some((409, None)), ..LINT };
        assert_eq!(question(&[alone], 0), "lint fails as on main since #409; nobody fixes it.");
    }

    #[test]
    fn a_failure_of_its_own_is_this_changes() {
        let own = Failing { job: "test", at: "tests/refund.rs:12", on_main: None };
        assert_eq!(question(&[own], 0), "test fails here and passes on main.");
        assert_eq!(cause(&own), "this change");
        assert_eq!(question(&[own, own], 0), "2 jobs fail here and pass on main.");
        assert_eq!(question(&[own, LINT], 0), "2 jobs fail; 1 fails on main too.");
        assert_eq!(question(&[LINT, LINT], 0), "2 jobs fail, all as they do on main.");
    }

    #[test]
    fn nothing_failing_counts_what_runs() {
        assert_eq!(question(&[], 0), "Every check passes.");
        assert_eq!(question(&[], 1), "Nothing fails; 1 job is still running.");
        assert_eq!(question(&[], 3), "Nothing fails; 3 jobs are still running.");
    }
}
