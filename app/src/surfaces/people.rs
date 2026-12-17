//! People: who is in the organization, their role, and where it applies.

use rune::{Cx, El, col};

use crate::State;
use crate::surfaces::Surface;
use crate::ui::{self, Pal, t};

pub(crate) fn module() -> Surface {
    Surface { chunk: "people", render }
}

/// Name, role, where, through which rule.
const PEOPLE: &[(&str, &str, &str, &str)] = &[
    ("Sam Rivera", "admin", "northwind", "role admin on the org"),
    ("Ana Lima", "maintain, billing", "payments/", "role maintain on payments/; billing on the org"),
    ("Lee Park", "write", "web/", "role write on web/"),
    ("Kim Oduya", "read", "northwind", "role read on the org"),
];

fn detail(x: &(&str, &str, &str, &str), p: &Pal) -> El {
    col()
        .key("person-detail")
        .w_full()
        .gap(ui::sp::X3)
        .child(t(x.0, ui::strong(), p.ink))
        .child(ui::kv("Role", x.1, p))
        .child(ui::kv("Where", x.2, p))
        .child(ui::kv("Rule", x.3, p))
}

#[inline(never)]
fn render(s: &State, cx: &mut Cx<State>) -> El {
    let p = ui::pal(s.dark(cx));
    let items: Vec<El> = PEOPLE
        .iter()
        .map(|x| ui::cells(&[(0.0, t(x.0, ui::body(), p.ink)), (130.0, t(x.1, ui::small(), p.muted))]).help(x.3.to_string()))
        .collect();
    let sel = s.selected().min(PEOPLE.len() - 1);
    let rows = ui::rows(s, "people-list", "fold-people", items, "Read-only members.", &p);
    let line = format!("{} people in {}.", PEOPLE.len(), s.org.name);
    col().key("people").w_full().h_full().gap(ui::sp::X4).child(ui::head(s, "People", s.org.name, "people", &p)).child(ui::ask_q(
        s,
        "people",
        Some(crate::choices::statement(&line, false)),
        None,
        || ui::split(s, "people-body", rows, detail(&PEOPLE[sel], &p), 380.0, 480.0, false, &p),
        &p,
    ))
}
