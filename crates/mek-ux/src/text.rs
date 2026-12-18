//! Which words of a line are code: a path, a directory, a file name, a sha, a Rust path. The app
//! sets each in the monospaced font, wherever it appears (owner, 2026-12-18).

/// File name endings that make a word a file.
const ENDINGS: &[&str] = &[
    ".css", ".env", ".go", ".html", ".js", ".json", ".lock", ".md", ".py", ".rs", ".sh", ".sql", ".tla", ".toml", ".ts", ".txt", ".yaml",
    ".yml",
];

/// The byte ranges of `line` that are code, in order. A word is a run without spaces, less
/// the punctuation a sentence puts around it.
pub fn code_ranges(line: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, ch) in line.char_indices().chain(std::iter::once((line.len(), ' '))) {
        match (ch.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                if let Some(r) = word(line, s, i) {
                    out.push(r);
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// Whether all of `line` is one code word.
pub fn is_code(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && code_ranges(t) == [(0, t.len())]
}

fn word(line: &str, mut s: usize, mut e: usize) -> Option<(usize, usize)> {
    let lead = |c: char| "(\"'`[".contains(c);
    let trail = |c: char| ")\"'`],;!?.:".contains(c);
    while s < e && line[s..e].starts_with(lead) {
        s += 1;
    }
    while s < e && line[s..e].ends_with(trail) {
        // A path's ":41" stays; a sentence's full stop, comma or colon goes.
        e -= line[s..e].chars().next_back().map_or(1, char::len_utf8);
    }
    let w = &line[s..e];
    code_word(w).then_some((s, e))
}

fn code_word(w: &str) -> bool {
    if w.len() < 2 || !w.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    // Text people write: URLs, refs, prices and versions are not code here.
    if w.starts_with("http") || w.starts_with('#') || w.starts_with('$') {
        return false;
    }
    let plain = w.chars().all(|c| c.is_ascii_alphanumeric() || "/._-:~@".contains(c));
    if !plain {
        return false;
    }
    let bare = w.split(':').next().unwrap_or(w);
    let file = ENDINGS.iter().any(|x| bare.ends_with(x) && bare.len() > x.len());
    let dir = w.len() > 1 && w.ends_with('/') && !w[..w.len() - 1].contains("//");
    let slashes = w.matches('/').count();
    let deep = slashes >= 2 && !w.contains("//");
    // `owner/repo`: one slash, a name of three or more on each side ("and/or" is not).
    let pair = slashes == 1 && w.split('/').all(|p| p.len() >= 3 && p.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)));
    let rust = w.contains("::") && !w.starts_with("::") && !w.ends_with("::");
    let sha = (7..=40).contains(&w.len())
        && w.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && w.chars().any(|c| c.is_ascii_digit());
    file || dir || deep || pair || rust || sha
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<&str> {
        code_ranges(line).into_iter().map(|(s, e)| &line[s..e]).collect()
    }

    #[test]
    fn paths_files_dirs_and_shas_are_code() {
        assert_eq!(words("lint fails at src/billing/period.rs:41."), ["src/billing/period.rs:41"]);
        assert_eq!(words("3 hunks under billing/ wait on you"), ["billing/"]);
        assert_eq!(words("passed at 7c1e9a4, reused"), ["7c1e9a4"]);
        assert_eq!(words("from mek/pull-request.js (the pipeline)"), ["mek/pull-request.js"]);
        assert_eq!(words("Rename Plan::tier to Plan::level"), ["Plan::tier", "Plan::level"]);
        assert_eq!(words("shares crates with northwind/gateway"), ["northwind/gateway"]);
        assert_eq!(words("config/deploy.env line 14"), ["config/deploy.env"]);
        assert_eq!(words("invoice.rs is 87% covered."), ["invoice.rs"]);
        assert!(is_code("payments/"));
        assert!(is_code("src/billing/invoice.rs"));
        assert!(!is_code("/"), "a breadcrumb's separator");
    }

    #[test]
    fn words_people_write_are_not() {
        for line in [
            "and/or",
            "2/3 passed",
            "$14.82 of $25",
            "#412 Prorate invoices",
            "time 0.3.37",
            "deadbeef",
            "1,212 jobs",
            "https://example.com/a/b",
            "N/A",
            "84%, was 98%",
            "Main is red.",
            "ok: done",
        ] {
            assert!(code_ranges(line).is_empty(), "{line}: {:?}", words(line));
        }
    }

    #[test]
    fn any_bytes_give_ranges_inside_the_line() {
        for line in ["", " ", "é/ü.rs", "a\u{202E}b/c/d", "::", "x:", "src/é.rs:4", "((a/b/c))"] {
            for (s, e) in code_ranges(line) {
                assert!(s < e && e <= line.len() && line.is_char_boundary(s) && line.is_char_boundary(e), "{line}");
            }
        }
    }
}
