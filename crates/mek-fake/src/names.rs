//! Word lists the universe draws its names, code and text from. Sorted where order doesn't matter.

pub(crate) const FIRST: &[&str] = &[
    "Aiko", "Amara", "Ana", "Arjun", "Bea", "Bilal", "Camila", "Chen", "Dara", "Diego", "Elif", "Emeka", "Femi", "Freya", "Hana",
    "Ibrahim", "Ines", "Ivan", "Jae", "Jonas", "Kai", "Kemal", "Lars", "Leila", "Lucia", "Mateo", "Mei", "Milan", "Nadia", "Nia", "Noor",
    "Olu", "Omar", "Pia", "Priya", "Quinn", "Ravi", "Rosa", "Sami", "Sana", "Sofia", "Tariq", "Tomas", "Uma", "Vera", "Wen", "Yara",
    "Yusuf", "Zane", "Zoe",
];

pub(crate) const LAST: &[&str] = &[
    "Abara",
    "Bauer",
    "Castro",
    "Dimitrov",
    "Eze",
    "Fischer",
    "Garcia",
    "Haddad",
    "Ito",
    "Jensen",
    "Kim",
    "Kowalski",
    "Lindqvist",
    "Mendes",
    "Nakamura",
    "Novak",
    "Okafor",
    "Olsen",
    "Park",
    "Patel",
    "Quispe",
    "Rossi",
    "Sato",
    "Silva",
    "Singh",
    "Tanaka",
    "Ueda",
    "Varga",
    "Wang",
    "Weber",
    "Xu",
    "Yilmaz",
    "Zhang",
    "Zielinski",
];

pub(crate) const ORG: &[&str] = &[
    "acme", "aurora", "basalt", "beacon", "cinder", "cobalt", "delta", "ember", "fathom", "fjord", "garnet", "harbor", "helix", "indigo",
    "juniper", "kestrel", "lumen", "meridian", "nimbus", "onyx", "orbit", "prism", "quartz", "rapids", "sable", "summit", "tidal", "umber",
    "vertex", "willow", "zenith",
];

pub(crate) const REPO: &[&str] = &[
    "api",
    "auth",
    "billing",
    "cache",
    "cli",
    "codec",
    "compiler",
    "config",
    "core",
    "crypto",
    "db",
    "deploy",
    "docs",
    "events",
    "gateway",
    "graph",
    "http",
    "index",
    "ingest",
    "ledger",
    "lexer",
    "log",
    "metrics",
    "net",
    "parser",
    "payments",
    "planner",
    "queue",
    "router",
    "runtime",
    "scheduler",
    "search",
    "server",
    "storage",
    "stream",
    "sync",
    "telemetry",
    "tls",
    "ui",
    "web",
    "worker",
];

pub(crate) const NOUN: &[&str] = &[
    "batch", "buffer", "cursor", "digest", "entry", "frame", "handle", "header", "key", "lease", "ledger", "limit", "manifest", "offset",
    "page", "peer", "policy", "quota", "record", "route", "schema", "session", "shard", "slot", "span", "table", "token", "window",
];

pub(crate) const VERB: &[&str] = &[
    "add", "bound", "cache", "check", "decode", "drop", "encode", "fix", "flush", "guard", "index", "merge", "parse", "refactor", "remove",
    "rename", "retry", "split", "stream", "validate",
];

pub(crate) const AGENT_KIND: &[&str] = &["github", "hive", "waaagh"];

pub(crate) const REVIEW_SERVICE: &[&str] = &["coderabbit", "copilot-review"];

pub(crate) const JOB: &[&str] =
    &["build", "clippy", "deny", "doc", "e2e", "fmt", "lock-rules", "miri", "provenance", "repo-rules", "test", "typos"];

pub(crate) const FAILURE: &[(&str, &str, &str)] = &[
    ("assertion `left == right` failed", "test", "the change"),
    ("error[E0308]: mismatched types", "build", "the change"),
    ("error[E0425]: cannot find value in this scope", "build", "the change"),
    ("error: this `if` has identical blocks", "clippy", "the change"),
    ("license `GPL-3.0` is not allowed", "deny", "the change"),
    ("thread 'main' panicked: called `Option::unwrap()` on a `None` value", "test", "the change"),
    ("timed out after 600s waiting for postgres", "e2e", "mek"),
    ("Diff in src/lib.rs at line 12", "fmt", "the change"),
    ("connection reset by peer", "e2e", "main"),
];

pub(crate) const FINDING: &[&str] = &[
    "a lock is held across an await",
    "an error is swallowed and the caller sees success",
    "the new public function has no test",
    "this allocates in a loop on the hot path",
    "this reads a size from the network without checked math",
    "this retries without a bound",
    "unbounded channel: memory grows with load",
];

pub(crate) const POLICY_RULE: &[&str] = &["billing", "legal", "network-routing", "personal-data", "security"];

pub(crate) const SETTING: &[(&str, &[&str])] = &[
    ("billing.notify_at", &["50", "80", "90"]),
    ("issues.close_on", &["checks", "landing"]),
    ("merge.batch", &["1", "4", "8"]),
    ("review.checklist", &["off", "on"]),
    ("review.self_approval_wait", &["0", "1h", "24h"]),
    ("stale.idle_days", &["3", "7", "14"]),
];

pub(crate) const ADVISORY: &[&str] = &[
    "denial of service through unbounded recursion",
    "heap overflow in a length prefix",
    "path traversal when unpacking an archive",
    "signature check skipped on an empty key",
    "timing leak in a comparison",
];

pub(crate) const SECRET_KIND: &[&str] = &["aws-access-key", "github-token", "private-key", "slack-webhook", "stripe-key"];

pub(crate) const DRIFT: &[&str] = &["a high-risk rule was removed", "a workflow gained a secret", "branch protection was weakened"];

pub(crate) const ISSUE: &[&str] = &[
    "crash on an empty input",
    "document the retry policy",
    "flaky timing in the e2e suite",
    "move the cache behind a trait",
    "slow cold start",
    "support a second provider",
    "the error doesn't say what to do next",
];

pub(crate) const STALE_WHY: &[&str] = &["blocked by the change below it", "red since its last push", "waiting on a review"];

pub(crate) const LANGUAGE_FILES: &[&str] = &["Cargo.lock", "Cargo.toml", "README.md", "mek/pull-request.js"];

/// A capitalized word from a list.
pub(crate) fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_default(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
}
