//! A change's files: what changed, by file, the ones that need you first; the selected file's
//! hunk shows beside the list.

use rune::{Cx, El, col, row};

use crate::State;
use crate::activity::Status;
use crate::surfaces::Surface;
use crate::ui::{self, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "files", render }
}

/// Path, lines added, removed, needs you, a line of its hunk.
const FILES: &[(&str, u32, u32, bool, &str)] = &[
    ("src/billing/proration.rs", 42, 8, true, "let cents = (used * whole_cents).div_ceil(days);"),
    ("src/billing/invoice.rs", 12, 3, true, "invoice.prorate(plan_change)?;"),
    ("src/billing/refund.rs", 9, 2, true, "refund.round_up(cents)"),
    ("src/api/invoices.rs", 6, 1, false, "let entry = charge_customer(&mut ledger, &inv)?;"),
    ("tests/proration.rs", 64, 0, false, "fn a_zero_day_period_charges_nothing() {"),
    ("docs/billing.md", 7, 2, false, "Proration counts whole days."),
    ("Cargo.lock", 4, 4, false, "version = \"1.4.2\""),
];

/// Opens file `i` in the review, scoped to it.
fn open(s: &mut State, _i: usize, tx: &mut rune::Tx) {
    s.scope = 3;
    s.go_at(mek_ux::Scope::Change, "review", tx);
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let items: Vec<El> = FILES
        .iter()
        .map(|f| {
            ui::cells(&[(24.0, ui::status(if f.3 { Status::Blocked } else { Status::Done }, &p)), (0.0, t(f.0, ui::body(), p.ink))])
                .help(format!("+{} −{}", f.1, f.2))
        })
        .collect();
    let sel = s.selected().min(FILES.len() - 1);
    let f = FILES[sel];
    let side = col()
        .key("file-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(f.0, ui::strong(), p.ink))
        .child(row().w_full().px(ui::sp::X3).py(ui::sp::X2).radius(ui::RADIUS).fill(p.raised).child(t(f.4, ui::mono(), p.ink).shrink()))
        .child(t(format!("+{} −{}", f.1, f.2), ui::small(), p.muted));
    let needs = FILES.iter().filter(|f| f.3).count();
    let line = format!("{needs} of {} files need you.", FILES.len());
    let rows = ui::rows_to(s, "file-list", "fold-files", items, "Files no rule asks you about.", Some(open), &p);
    col().key("files").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "Files", &format!("#{}", s.number()), "files", &p)).child(
        ui::ask_q(
            s,
            "files",
            Some(crate::choices::statement(&line, false)),
            None,
            || ui::split(s, "files-body", rows, side, 380.0, 480.0, false, &p),
            &p,
        ),
    )
}
