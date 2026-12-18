//! Masks what looks like a secret in a job's log before mek quotes the log in an issue (#41).
//!
//! GitHub masks the secrets a workflow is given as `***`, and mek only ever gets the masked log. What is
//! made from a secret isn't masked: a token minted while the job runs, a secret in base64, a private key
//! the job prints. An issue outlives the log, and its text goes out in notification emails at once. So the
//! shapes such values take are replaced with [`MASK`] before anything is quoted:
//!
//! - GitHub's tokens (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`), AWS access keys (`AKIA`,
//!   `ASIA`) and Slack tokens (`xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`);
//! - a PEM private key block, from its `-----BEGIN` line through its `-----END` line, or to the log's end;
//! - the value after a name ending in `key`, `token`, `secret`, `password`, `passwd` or `pwd` and an `=`
//!   or a `:`, the word after `Bearer`, and the word after `Basic` in an `Authorization:` header;
//! - a run of at least 32 hex digits, but not of exactly 40, a commit's id, and a run of at least 32
//!   base64 characters with a capital, a small letter and a digit in it.
//!
//! It masks too much rather than too little, and it is no guarantee: erk, the platform's scrubber
//! (docs/platform.md), replaces it when it lands.

/// What a masked value is replaced with.
pub(crate) const MASK: &str = "[masked]";

/// Where a token of a known kind starts; at least [`MIN_AFTER_PREFIX`] characters follow.
const PREFIXES: &[&str] = &["AKIA", "ASIA", "gho_", "ghp_", "ghr_", "ghs_", "ghu_", "github_pat_", "xoxa-", "xoxb-", "xoxp-", "xoxr-"];

const MIN_AFTER_PREFIX: usize = 16;

/// The ends of a name whose value is masked, in small letters.
const NAMES: &[&str] = &["key", "passwd", "password", "pwd", "secret", "token"];

/// The words whose next word is masked, in small letters, with their space.
const SCHEMES: &[&str] = &["basic ", "bearer "];

/// The shortest run of hex digits or of base64 that is masked.
const MIN_RUN: usize = 32;

/// `log` with what looks like a secret replaced with [`MASK`].
pub(crate) fn scrub(log: &str) -> String {
    let mut out = String::with_capacity(log.len());
    let mut in_key = false;
    for line in log.split_inclusive('\n') {
        let (text, end) = line.strip_suffix('\n').map_or((line, ""), |text| (text, "\n"));
        if in_key {
            in_key = !text.contains("-----END");
            continue;
        }
        let begin = text.find("-----BEGIN").filter(|at| text.get(*at..).is_some_and(|rest| rest.contains("PRIVATE KEY")));
        if let Some(at) = begin {
            out.push_str(&scrub_line(text.get(..at).unwrap_or_default()));
            out.push_str(MASK);
            out.push_str(end);
            in_key = !text.get(at..).is_some_and(|rest| rest.contains("-----END"));
            continue;
        }
        out.push_str(&scrub_line(text));
        out.push_str(end);
    }
    out
}

/// One line, its secrets masked.
fn scrub_line(line: &str) -> String {
    let mut masked = named_values(line);
    masked.extend(runs(line));
    masked.sort_unstable();
    let mut out = String::with_capacity(line.len());
    let mut at = 0usize;
    for (start, end) in masked {
        if end <= at {
            continue;
        }
        if start >= at {
            out.push_str(line.get(at..start).unwrap_or_default());
            out.push_str(MASK);
        }
        at = end;
    }
    out.push_str(line.get(at..).unwrap_or_default());
    out
}

/// Whether `b` can be part of a token: base64, its URL-safe kind, and `-`, `_`.
fn token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'_' | b'-')
}

/// The byte ranges of values named as secrets, and of the word after a scheme.
fn named_values(line: &str) -> Vec<(usize, usize)> {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let skip = |mut at: usize, what: &[u8]| {
        while bytes.get(at).is_some_and(|b| what.contains(b)) {
            at = at.saturating_add(1);
        }
        at
    };
    // The value from `at`: quoted to its closing quote, else to a space or a separator.
    let value = |at: usize| -> Option<(usize, usize)> {
        let quote = bytes.get(at).copied().filter(|b| matches!(b, b'"' | b'\''));
        let start = if quote.is_some() { at.saturating_add(1) } else { at };
        let mut end = start;
        while let Some(b) = bytes.get(end) {
            let stops = match quote {
                Some(quote) => *b == quote,
                None => b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b',' | b';' | b'&' | b')' | b']' | b'}'),
            };
            if stops {
                break;
            }
            end = end.saturating_add(1);
        }
        (end > start).then_some((start, end))
    };
    let mut out = Vec::new();
    for name in NAMES {
        for (at, _) in lower.match_indices(name) {
            let after = skip(at.saturating_add(name.len()), b"\"'");
            let after = skip(after, b" \t");
            if !matches!(bytes.get(after), Some(b'=' | b':')) {
                continue;
            }
            let after = skip(after.saturating_add(1), b" \t");
            out.extend(value(after));
        }
    }
    let header = lower.find("authorization:");
    for scheme in SCHEMES {
        for (at, _) in lower.match_indices(scheme) {
            // "basic" is a common word: only a header's makes the next word a secret.
            if *scheme == "basic " && header.is_none_or(|header| header >= at) {
                continue;
            }
            out.extend(value(skip(at.saturating_add(scheme.len()), b" \t")));
        }
    }
    out
}

/// The byte ranges of runs of token bytes that look like a secret.
fn runs(line: &str) -> Vec<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        if !bytes.get(at).copied().is_some_and(token_byte) {
            at = at.saturating_add(1);
            continue;
        }
        let start = at;
        while bytes.get(at).copied().is_some_and(token_byte) {
            at = at.saturating_add(1);
        }
        let run = line.get(start..at).unwrap_or_default();
        let known = PREFIXES.iter().filter_map(|prefix| {
            let from = run.find(prefix)?;
            (run.len().saturating_sub(from).saturating_sub(prefix.len()) >= MIN_AFTER_PREFIX).then_some(from)
        });
        if let Some(from) = known.min() {
            out.push((start.saturating_add(from), at));
        } else if run.len() >= MIN_RUN && looks_random(run) {
            out.push((start, at));
        }
    }
    out
}

/// All hex digits, but not exactly 40 (a commit's id), or base64 with a capital, a small letter and a digit.
fn looks_random(run: &str) -> bool {
    let has = |f: fn(&u8) -> bool| run.as_bytes().iter().any(f);
    let hex = run.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && run.len() != 40) || (!hex && has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase) && has(u8::is_ascii_digit))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each shape, made at run time so the file itself holds no token that a scanner would flag.
    fn shapes() -> Vec<(String, String)> {
        let tail = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4";
        let mut out: Vec<(String, String)> = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_11AB_"]
            .iter()
            .map(|prefix| (format!("cloning with {prefix}{tail} now"), format!("{prefix}{tail}")))
            .collect();
        let aws = format!("AKIA{}", "Q".repeat(16));
        out.push((format!("aws_access_key_id {aws} set"), aws));
        let slack = format!("xoxb-{}", "1234567890-abcdef");
        out.push((format!("posting as {slack}"), slack));
        for named in [
            "API_KEY=hunter2secretvalue",
            "token: hunter2secretvalue",
            "\"password\": \"hunter2secretvalue\"",
            "DB_PASSWD = hunter2secretvalue",
        ] {
            out.push((format!("env {named}"), "hunter2secretvalue".to_owned()));
        }
        out.push(("Authorization: Bearer hunter2secretvalue".to_owned(), "hunter2secretvalue".to_owned()));
        out.push(("> authorization: Basic c2VjcmV0dmFsdWU".to_owned(), "c2VjcmV0dmFsdWU".to_owned()));
        let hex41 = format!("{}a", "0123456789".repeat(4));
        out.push((format!("id {hex41}"), hex41));
        let hex = "0123456789abcdef".repeat(3);
        out.push((format!("digest {hex}"), hex));
        let base64 = "aGVsbG8gd29ybGQ1MjM0NTY3ODkwQUJDREVGR0hJSktM".to_owned();
        out.push((format!("export X={base64}"), base64.clone()));
        out.push((format!("echo {base64} | base64 -d"), base64));
        out
    }

    #[test]
    fn every_token_shape_is_masked() {
        for (line, secret) in shapes() {
            let scrubbed = scrub(&line);
            assert!(!scrubbed.contains(&secret), "{secret} left in {scrubbed}");
            assert!(scrubbed.contains(MASK), "{scrubbed}");
        }
    }

    #[test]
    fn a_private_key_block_is_masked_whole_also_without_its_end() {
        let body = "MIIEowIBAAKCAQEA0Z3VS5JJcds3xfn\nabcdefGHIJKL0123\n";
        let log = format!("step 1\nkey: -----BEGIN RSA PRIVATE KEY-----\n{body}-----END RSA PRIVATE KEY-----\nstep 2\n");
        assert_eq!(scrub(&log), format!("step 1\nkey: {MASK}\nstep 2\n"));
        let cut = format!("step 1\n-----BEGIN OPENSSH PRIVATE KEY-----\n{body}");
        assert_eq!(scrub(&cut), format!("step 1\n{MASK}\n"));
    }

    #[test]
    fn ordinary_log_lines_stay_as_they_are() {
        for line in [
            "   Compiling mek v0.1.0 (/home/runner/work/mek/mek)",
            "error[E0425]: cannot find value `key` in this scope",
            "test api::tests::a_token_is_refused ... ok",
            "thread 'main' panicked at src/lib.rs:12:5:",
            "Some(\"monkey\") == None",
            "***",
            "HEAD is now at 0123456789abcdef0123456789abcdef01234567 Merge pull request",
            "the basic idea of the test",
        ] {
            assert_eq!(scrub(line), line);
        }
    }
}
