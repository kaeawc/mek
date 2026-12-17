//! Pipeline: rendered from `mek/pull-request.js`. Its jobs, what each waits on and the inputs
//! that name it; and for one change, which jobs were skipped and why. The graph lives here.

use rune::{Cx, El, col, row};

use crate::State;
use crate::activity::Status;
use crate::fold::{self, Class};
use crate::surfaces::Surface;
use crate::ui::{self, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "pipeline", render }
}

/// Job, depth in the graph, waits on, inputs, what happened on the change.
const JOBS: &[(&str, usize, &str, &str, &str)] = &[
    ("plan", 0, "", "mek/pull-request.js", "ran · no machine"),
    ("lock-rules", 1, "plan", "Cargo.lock (both versions)", "ran · no machine"),
    ("repo-rules", 1, "plan", "repo-rules.toml", "ran · no machine"),
    ("build", 1, "plan", "src/**, Cargo.lock, toolchain", "reused · run 8790"),
    ("lint", 2, "build", "src/**, clippy.toml", "ran · failed"),
    ("test-unit", 2, "build", "src/**, tests/unit", "reused · run 8790"),
    ("test-postgres", 2, "build", "src/sync/**, tests/sync, Postgres 17.2", "ran · flaky fail"),
    ("test-e2e", 2, "build", "src/**, tests/e2e.rs", "running"),
    ("index", 2, "build", "src/**", "reused · run 8790"),
    ("docs", 1, "plan", "docs/**", "skipped: no file under docs/ changed"),
];

const SOURCE: &[&str] = &[
    "// mek/pull-request.js: runs on each pull request, on the files after the merge.",
    "export default function (change) {",
    "  const p = plan(config);",
    "  lockRules({ deny: ['aws-lc-sys'] });",
    "  repoRules();",
    "  const build = p.job('build', { inputs: ['src/**', 'Cargo.lock'] });",
    "  for (const t of ['lint', 'test-unit', 'test-postgres', 'test-e2e', 'index'])",
    "    p.job(t, { after: build });",
    "  if (change.touches('docs/**')) p.job('docs');",
    "  return p;",
    "}",
];

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let status = |outcome: &str| {
        if outcome.contains("failed") || outcome.contains("flaky") {
            Status::Error
        } else if outcome.starts_with("skipped") {
            Status::Idle
        } else if outcome.starts_with("running") {
            Status::Working
        } else {
            Status::Done
        }
    };
    let job = |n: usize| {
        let (name, depth, after, inputs, outcome) = JOBS[n];
        ui::cells(&[
            (24.0, ui::status(status(outcome), &p)),
            (0.0, row().pl(depth as f32 * ui::sp::X4).child(t(name, ui::body(), p.ink))),
            (120.0, t(outcome.split(" · ").next().unwrap_or(outcome), ui::small(), p.muted)),
        ])
        .help(format!("{} · inputs {inputs} · {outcome}", if after.is_empty() { "first".to_string() } else { format!("after {after}") }))
        .key(format!("job-{name}"))
    };
    // What needs a look (red, running) stays; jobs that passed, were reused or skipped fold.
    let f = fold::fold(JOBS.len(), usize::MAX, |n| match status(JOBS[n].4) {
        Status::Error | Status::Blocked => Class::Decide(0),
        Status::Working => Class::Decide(1),
        _ => Class::Fold { group: "jobs", why: "Passed, reused, or skipped with a reason." },
    })
    .fit(ui::rows_here());
    let mut graph = col().key("pipeline-graph").w_full().gap(ui::sp::X1);
    for &n in &f.shown {
        graph = graph.child(job(n));
    }
    let open = s.is_open("fold-jobs");
    graph = graph.child(ui::fold_line(
        "fold-jobs",
        format!("Passed, reused or skipped · {}", f.folded()),
        "Passed, reused, or skipped with a reason.",
        open,
        &p,
    ));
    if open {
        for n in f.over.iter().chain(f.groups.iter().flat_map(|g| g.members.iter())) {
            graph = graph.child(job(*n));
        }
    }
    let source = || {
        let mut src = col().key("pipeline-source").w_full().px(ui::sp::X3).py(ui::sp::X2).gap(1.0).radius(ui::RADIUS).fill(p.raised);
        for l in SOURCE {
            src = src.child(ui::code(*l, p.ink));
        }
        ui::wide("pipeline-src", 520.0, src)
    };
    col().key("pipeline").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Pipeline", "mek/pull-request.js", "pipeline", &p)).child(
        ui::ask(
            s,
            "pipeline",
            None,
            || ui::split(s, "pipeline-body", graph, ui::more(s, "pipeline-src", "Source", source, &p), 440.0, 520.0, false, &p),
            &p,
        ),
    )
}
