//! Headless tests of the shell and every surface: no window, no GPU, the virtual clock only.

use super::*;
use rune::split::hook;
use rune::{Env, Mods, Runtime};
use std::cell::RefCell;
use std::rc::Rc;

const SIZE: (f32, f32) = (1280.0, 800.0);
const DT: f64 = 1.0 / 60.0;

fn runtime() -> Runtime<State> {
    let mut rt = app().headless_runtime(SIZE, Env::new(false, 1.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..4 {
        rt.frame(DT);
    }
}

fn open(rt: &mut Runtime<State>, chunk: &str) {
    let chunk = chunk.to_string();
    rt.update(move |s, tx| s.go_chunk(&chunk, tx));
    settle(rt);
}

/// Goes one level in: taps the screen's question.
fn deeper(rt: &mut Runtime<State>) {
    let key = ui::deeper_key(rt.state.chunk());
    if ui::form_for(rect(rt, "root").map_or(1440.0, |r| r[2])) == ui::Form::Phone && !rt.state.is_open(key) {
        rt.click("answer");
        settle(rt);
    }
    assert!(rt.find(&format!("{key}-body")).is_some(), "what is behind the question is there");
}

/// Records which chunks the app asked for, through Rune's split hook.
fn record() -> (hook::SplitHookGuard, Rc<RefCell<Vec<&'static str>>>) {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let guard = hook::install(move |name| {
        seen.borrow_mut().push(name);
        Ok(())
    });
    (guard, calls)
}

#[test]
fn every_surface_has_a_slot() {
    for s in SURFACES {
        assert!(slot_for(s.chunk).is_some(), "{} has no split slot", s.chunk);
    }
    assert!(slot_for("nothing").is_none());
    assert_eq!(State::new().slots.len(), SURFACES.len());
}

#[test]
fn startup_loads_the_inbox_chunk_first_and_the_rest_once_it_is_up() {
    let (_guard, calls) = record();
    let mut rt = app().headless_runtime(SIZE, Env::new(false, 1.0));
    rt.frame(DT);
    assert_eq!(*calls.borrow(), vec!["inbox"], "the first frame waits on the inbox alone");
    settle(&mut rt);
    assert!(rt.find("inbox").is_some(), "the inbox renders");
    // Then every other chunk, so no click waits on one.
    assert_eq!(calls.borrow().len(), SURFACES.len());
    assert_eq!(calls.borrow()[0], "inbox");
}

#[test]
fn every_surface_renders_from_its_own_chunk() {
    let (_guard, calls) = record();
    let mut rt = runtime();
    for s in SURFACES {
        open(&mut rt, s.chunk);
        assert_eq!(rt.state.chunk(), s.chunk);
        assert!(rt.state.slots[rt.state.surface].is_ready(), "{} loaded", s.chunk);
        assert!(rt.find(s.chunk).is_some(), "{} renders its root", s.chunk);
        assert!(rt.find("surface-head").is_some(), "{} has its head", s.chunk);
        assert!(rt.find("answer").is_some(), "{} answers in one line first", s.chunk);
        assert!(rt.find("placeholder").is_none() && rt.find("failed").is_none(), "{}", s.chunk);
    }
    let mut asked: Vec<_> = calls.borrow().clone();
    asked.sort_unstable();
    let mut chunks: Vec<_> = SURFACES.iter().map(|s| s.chunk).collect();
    chunks.sort_unstable();
    assert_eq!(asked, chunks, "each chunk loads once");
}

#[test]
fn every_surface_renders_in_both_themes() {
    for theme in [ThemeMode::Light, ThemeMode::Dark] {
        let mut rt = runtime();
        rt.update(move |s, _| s.theme = theme);
        for s in SURFACES {
            open(&mut rt, s.chunk);
            assert!(rt.find(s.chunk).is_some(), "{} in {theme:?}", s.chunk);
        }
    }
}

#[test]
fn every_action_is_bound_and_dispatchable() {
    let km = keymap();
    let mut rt = runtime();
    for a in ACTIONS {
        if a.key.is_some() {
            assert!(km.bindings_for_action(a.id).next().is_some(), "{} has its key bound", a.id);
        }
        open(&mut rt, a.surface());
        assert!(rt.is_action_available(a.id), "{} is available on {}", a.id, a.surface());
        assert!(rt.dispatch_action(a.id), "{} dispatches", a.id);
        rt.frame(DT);
        assert_eq!(rt.state.ran.last(), Some(&a.id));
        let toast = rt.state.toast.clone().unwrap_or_default();
        assert!(toast.ends_with("Done"), "{}: plain words: {toast}", a.id);
        assert_eq!(rt.state.last, Some(a.id), "its command is a step in, for Undo and the drill-down");
    }
}

#[test]
fn every_action_has_a_button_on_its_surface() {
    let mut rt = runtime();
    for a in ACTIONS.iter().filter(|a| !ui::navigates(a.id)) {
        if ui::asks(a.surface()) {
            // A surface that asks a question keeps one primary, in its answer; its other
            // actions are in the palette, with no "Actions" button.
            open(&mut rt, a.surface());
            assert!(rt.find("actions-more").is_none() && rt.find("actions-menu").is_none(), "{} has no Actions button", a.surface());
            assert!(palette_rows(&a.label.to_lowercase()).contains(&PaletteRow::Action(a.id)), "{} is in the palette", a.id);
            let id = a.id;
            rt.update(move |s, tx| choose(s, PaletteRow::Action(id), tx));
            settle(&mut rt);
            assert_eq!(rt.state.ran.last(), Some(&a.id), "the palette runs {id}");
            continue;
        }
        open(&mut rt, a.surface());
        let key = format!("act-{}", a.id);
        if rt.find(&key).is_none() && rt.find("actions-more").is_some() {
            rt.click("actions-more");
            settle(&mut rt);
        }
        assert!(rt.find(&key).is_some(), "{key} is on {}, at most one step in", a.surface());
        rt.click(&key);
        rt.frame(DT);
        assert_eq!(rt.state.ran.last(), Some(&a.id), "pressing {key}");
    }
}

/// An action that only takes you somewhere has no button: the palette and its key reach it.
#[test]
fn going_somewhere_is_a_row_key_or_palette_never_a_button() {
    let mut rt = runtime();
    for id in ui::NAVIGATES {
        let a = ui::action(id);
        assert!(palette_rows(&a.label.to_lowercase()).contains(&PaletteRow::Action(id)), "{id} is in the palette");
        open(&mut rt, a.surface());
        if rt.find("actions-more").is_some() {
            rt.click("actions-more");
            settle(&mut rt);
        }
        assert!(rt.find(&format!("act-{id}")).is_none(), "{id} is no button");
        rt.update(move |s, tx| choose(s, PaletteRow::Action(id), tx));
        settle(&mut rt);
        assert_eq!(rt.state.ran.last(), Some(&a.id), "the palette runs {id}");
    }
    // No button anywhere is named for going somewhere.
    const WORDS: &[&str] = &["open", "view", "show", "go", "see", "browse"];
    each_screen(|rt, chunk, size| {
        for e in rt.elements() {
            if e.role != "button" || !on_screen(&e) {
                continue;
            }
            let name = e.label.clone().or(e.text.clone()).unwrap_or_default().to_lowercase();
            let first = name.split_whitespace().next().unwrap_or("");
            assert!(!WORDS.contains(&first), "{chunk} at {size:?}: the button {:?} only goes somewhere: make the row open it", e.path);
        }
    });
}

/// A list row with a destination opens it on one click; pointing at it only previews.
#[test]
fn a_row_that_leads_somewhere_opens_on_click() {
    for (chunk, level) in [
        ("changes", Scope::You),
        ("repos", Scope::You),
        ("dir", Scope::Dir),
        ("org", Scope::Org),
        ("files", Scope::Change),
        ("search", Scope::You),
    ] {
        let mut rt = runtime_at((1440.0, 900.0));
        rt.update(move |s, tx| {
            s.dir = "payments".into();
            s.repo_view = 2;
            s.go_at(level, chunk, tx);
        });
        settle(&mut rt);
        let link = rt
            .elements()
            .into_iter()
            .find(|e| on_screen(e) && e.role == "link" && e.test_id.as_deref() == Some(ui::ROW_ID))
            .and_then(|e| e.key)
            .unwrap_or_else(|| panic!("{chunk}: a row that opens"));
        let before = (rt.state.surface, rt.state.level, rt.state.repo.clone(), rt.state.number);
        rt.click(&link);
        settle(&mut rt);
        let after = (rt.state.surface, rt.state.level, rt.state.repo.clone(), rt.state.number);
        assert_ne!(before, after, "{chunk}: clicking {link} opens it");
    }
    let mut rt = runtime_at((1440.0, 900.0));
    deeper(&mut rt);
    rt.click("decision-0");
    settle(&mut rt);
    assert_ne!(rt.state.chunk(), "inbox", "a decision opens where it is decided");
}

#[test]
fn an_action_is_only_available_on_its_surface() {
    let mut rt = runtime();
    open(&mut rt, "review");
    assert!(rt.is_action_available("review.approve"));
    assert!(!rt.is_action_available("issues.claim"));
    assert!(!rt.is_action_available("billing.limit"));
}

#[test]
fn keys_dispatch_their_actions() {
    let mut rt = runtime();
    open(&mut rt, "review");
    rt.key(KeyEvent { key: Key::Text("a".into()), mods: Mods::default() });
    rt.frame(DT);
    assert_eq!(rt.state.ran.last(), Some(&"review.approve"));
    open(&mut rt, "issues");
    rt.key(KeyEvent { key: Key::Text("c".into()), mods: Mods::default() });
    rt.frame(DT);
    assert_eq!(rt.state.ran.last(), Some(&"issues.claim"), "the same key on another surface is that surface's action");
}

#[test]
fn the_palette_lists_every_action_with_its_key_and_command() {
    let rows = palette_rows("");
    for a in ACTIONS {
        assert!(rows.contains(&PaletteRow::Action(a.id)), "{} in the palette", a.id);
    }
    for i in 0..SURFACES.len() {
        assert!(rows.contains(&PaletteRow::Go(i)));
    }
    let mut rt = runtime();
    assert!(rt.dispatch_action(PALETTE));
    settle(&mut rt);
    assert!(rt.state.palette.is_some(), "the palette opens");
    assert!(rt.find("palette").is_some());
    assert!(rt.find("palette-row-inbox.delegate").is_some(), "the first row is drawn");
    assert_eq!(palette_rows("mek review approve"), vec![PaletteRow::Action("review.approve")]);
    assert_eq!(palette_rows("set limit"), vec![PaletteRow::Action("billing.limit")]);
}

#[test]
fn the_palette_runs_an_action_on_another_surface() {
    let (_guard, calls) = record();
    let mut rt = runtime();
    rt.dispatch_action(PALETTE);
    settle(&mut rt);
    rt.click("palette-row-inbox.done");
    settle(&mut rt);
    assert!(rt.state.palette.is_none(), "choosing closes the palette");
    assert_eq!(rt.state.ran.last(), Some(&"inbox.done"));
    rt.dispatch_action(PALETTE);
    settle(&mut rt);
    rt.update(|s, _| s.palette.as_mut().map(|p| p.query = TextEdit::new("raise limit")).unwrap_or(()));
    settle(&mut rt);
    let rows = palette_rows("raise limit");
    assert!(rows.is_empty() || rows.iter().all(|r| matches!(r, PaletteRow::Action(_))));
    rt.update(|s, tx| choose(s, PaletteRow::Action("billing.request"), tx));
    settle(&mut rt);
    assert_eq!(rt.state.chunk(), "billing", "the palette opened the action's surface");
    assert_eq!(rt.state.ran.last(), Some(&"billing.request"));
    assert!(calls.borrow().contains(&"billing"));
}

#[test]
fn routes_round_trip() {
    for i in 0..SURFACES.len() {
        let path = path_for(i, "northwind", "gateway", 88);
        assert!(path.starts_with("/app/"), "{path}");
        let r = parse_route(&path).unwrap_or_else(|| panic!("{path} parses"));
        assert_eq!(r.surface, i, "{path}");
        let abs = format!("https://mek.example{path}?tab=1#top");
        assert_eq!(parse_route(&abs).map(|r| r.surface), Some(i), "{abs}");
    }
    let r = parse_route("/app/northwind/site/changes/7/review").expect("review");
    assert_eq!((SURFACES[r.surface].chunk, r.repo.as_str(), r.number), ("review", "site", 7));
    // Every tab at every scope round-trips to its surface and scope.
    for tb in mek_ux::TABS {
        let path = fill(tb.route, "northwind", "payments", "gateway", 88);
        let r = parse_route(&path).unwrap_or_else(|| panic!("{path} parses"));
        assert_eq!((SURFACES[r.surface].chunk, r.level), (tb.chunk, tb.scope), "{path}");
    }
    assert_eq!(parse_route("/app/search").map(|r| SURFACES[r.surface].chunk), Some("search"), "a literal route beats /{{owner}}");
    let r = parse_route("/app/northwind/payments").expect("a directory");
    assert_eq!((SURFACES[r.surface].chunk, r.dir.as_str()), ("dir", "payments"));
    assert_eq!(parse_route("/app/northwind/ledger").map(|r| SURFACES[r.surface].chunk), Some("repo"), "a repository is no directory");
    assert_eq!(parse_route("/application"), None);
    assert_eq!(parse_route("/app/northwind/ledger/changes/x/review"), None);
}

#[test]
fn url_changes_move_the_app() {
    let mut rt = runtime();
    rt.update(|s, tx| on_url(s, "https://mek.example/app/northwind/gateway/security", tx));
    settle(&mut rt);
    assert_eq!((rt.state.chunk(), rt.state.repo.as_str()), ("security", "gateway"));
    assert!(rt.find("security").is_some());
}

#[test]
fn mek_ux_keys_become_rune_keys() {
    assert_eq!(rune_keys("cmd-shift-o"), "mod+shift+o");
    assert_eq!(rune_keys("g c"), "g c");
    assert_eq!(rune_keys("shift-d"), "shift+d");
    assert_eq!(rune_keys("cmd-enter"), "mod+enter");
    assert_eq!(rune_keys("f12"), "f12");
    for a in ACTIONS {
        if let Some(k) = a.key {
            assert!(rune::KeySequence::parse(&rune_keys(k)).is_ok(), "{}: {k}", a.id);
        }
    }
}

#[test]
fn a_stale_chunk_says_reload() {
    let _guard =
        hook::install(|name| if name == "billing" { Err(SplitError::stale("aaaabbbbccccdddd", "1111222233334444")) } else { Ok(()) });
    let mut rt = runtime();
    open(&mut rt, "billing");
    assert!(rt.find("failed").is_some(), "the failure shows");
    assert!(rt.find_by_role("button", "Reload").is_ok(), "a stale build asks for a reload, not a retry");
}

#[test]
fn nothing_changes_at_rest() {
    let mut rt = runtime();
    settle(&mut rt);
    // Loaded and idle: poll reports no visible change, so an idle window draws nothing.
    assert!(!rt.update_if(|s, tx| poll(s, 10.0, tx)));
}

#[test]
fn every_surface_has_a_scene() {
    for s in SURFACES {
        assert!(SCENES.iter().any(|(name, _)| *name == s.chunk), "{} has a scene", s.chunk);
    }
}

/// The sizes every surface must work at: phone, tablet, a small desktop window, a wide one.
const SIZES: &[(f32, f32)] = &[(360.0, 740.0), (768.0, 1024.0), (1024.0, 700.0), (1440.0, 900.0)];

fn rect(rt: &Runtime<State>, key: &str) -> Option<[f32; 4]> {
    rt.elements().iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).map(|e| e.rect)
}

fn runtime_at(size: (f32, f32)) -> Runtime<State> {
    let mut rt = app().headless_runtime(size, Env::new(false, 1.0));
    settle(&mut rt);
    rt
}

/// Elements that reach past the window's width, outside any box that scrolls sideways.
fn overflow(rt: &Runtime<State>, w: f32) -> Vec<String> {
    let els = rt.elements();
    let in_x_scroll = |mut i: usize| loop {
        match els[i].parent {
            Some(p) if els[p].scroll_axes[0] => return true,
            Some(p) => i = p,
            None => return false,
        }
    };
    els.iter()
        .enumerate()
        .filter(|(_, e)| !e.exiting && !e.virtual_extent && e.rect[2] > 0.5 && e.rect[3] > 0.5)
        .filter(|(_, e)| e.rect[0] < -0.5 || e.rect[0] + e.rect[2] > w + 0.5)
        .filter(|(i, _)| !in_x_scroll(*i))
        .map(|(_, e)| format!("{} {:?} {:?}", e.path, e.key, e.rect))
        .collect()
}

#[test]
fn forms_follow_the_width() {
    use ui::{Form, form_for};
    assert_eq!(form_for(360.0), Form::Phone);
    assert_eq!(form_for(599.0), Form::Phone);
    assert_eq!(form_for(768.0), Form::Tablet);
    assert_eq!(form_for(1024.0), Form::Small);
    assert_eq!(form_for(1440.0), Form::Wide);
}

#[test]
fn every_surface_fits_every_size() {
    for &size in SIZES {
        let mut rt = runtime_at(size);
        for s in SURFACES {
            open(&mut rt, s.chunk);
            assert!(rt.find(s.chunk).is_some(), "{} renders at {size:?}", s.chunk);
            let over = overflow(&rt, size.0);
            assert!(over.is_empty(), "{} at {size:?} reaches past the window:\n{}", s.chunk, over.join("\n"));
            if choices::question(s.chunk).is_some_and(|q| !q.choices.is_empty()) {
                let r = rt
                    .elements()
                    .into_iter()
                    .find(|e| !e.exiting && e.test_id.as_deref() == Some(ui::PRIMARY_ID))
                    .map(|e| e.rect)
                    .unwrap_or_else(|| panic!("{} at {size:?}: no filled button", s.chunk));
                assert!(
                    r[0] >= 0.0 && r[0] + r[2] <= size.0 + 0.5 && r[1] >= 0.0 && r[1] + r[3] <= size.1 + 0.5,
                    "{} at {size:?}: the filled button is off screen at {r:?}",
                    s.chunk
                );
            }
        }
    }
}

#[test]
fn a_phone_has_a_bottom_bar_and_sheets() {
    let mut rt = runtime_at((360.0, 740.0));
    for chunk in PHONE_NAV {
        assert!(rt.find(&format!("nav-{chunk}")).is_some(), "{chunk} in the bottom bar");
    }
    assert!(rt.find("nav-repos").is_none(), "the rest wait behind You");
    rt.click("nav-more");
    settle(&mut rt);
    rt.click("nav-repos");
    settle(&mut rt);
    assert_eq!((rt.state.chunk(), rt.state.level), ("repos", Scope::You));
    assert!(rt.state.sheet.is_none());
    // A scope's tabs sit in a sheet from the top bar: three, then "More".
    rt.update(|s, tx| s.go_at(Scope::Repo, "repo", tx));
    settle(&mut rt);
    assert!(rt.find("tabs").is_none(), "no tab row on a phone");
    rt.click("scope-tabs");
    settle(&mut rt);
    let shown = mek_ux::tabs(Scope::Repo).filter(|tb| rt.find(&format!("tab-{}", tb.chunk)).is_some()).count();
    assert_eq!(shown, PHONE_TABS, "at most three before More");
    rt.click("tabs-more");
    settle(&mut rt);
    assert_eq!(
        mek_ux::tabs(Scope::Repo).filter(|tb| rt.find(&format!("tab-{}", tb.chunk)).is_some()).count(),
        mek_ux::tabs(Scope::Repo).count()
    );
    rt.click("tab-issues");
    settle(&mut rt);
    assert_eq!((rt.state.chunk(), rt.state.level), ("issues", Scope::Repo));
    // Every action of a surface that asks nothing is reachable in its Actions sheet.
    let quiet = SURFACES
        .iter()
        .map(|s| s.chunk)
        .find(|c| !ui::asks(c) && ACTIONS.iter().filter(|a| a.surface() == *c).count() > 1)
        .expect("a surface that asks nothing");
    open(&mut rt, quiet);
    assert!(rt.find("actions-menu").is_some(), "{quiet} has an Actions menu");
    open(&mut rt, "review");
    assert!(rt.find("actions-menu").is_none(), "a surface that asks has its primary in the answer, and no Actions menu");
    open(&mut rt, quiet);
    rt.click("actions-menu");
    settle(&mut rt);
    for a in ACTIONS.iter().filter(|a| a.surface() == quiet && !ui::navigates(a.id)) {
        assert!(rt.find(&format!("act-{}", a.id)).is_some(), "{} reachable on a phone", a.id);
    }
    // Targets a thumb presses are at least 44 points tall.
    let acts: Vec<String> =
        ACTIONS.iter().filter(|a| a.surface() == quiet && !ui::navigates(a.id)).map(|a| format!("act-{}", a.id)).collect();
    for key in ["nav-more", "sheet-close"].into_iter().chain(acts.iter().map(String::as_str)) {
        let r = rect(&rt, key).unwrap_or_else(|| panic!("{key}"));
        assert!(r[3] >= 44.0, "{key} is {} tall", r[3]);
    }
}

/// A phone shows three decisions and folds the rest; a taller window shows what fits, and folds
/// only what doesn't.
#[test]
fn the_decisions_shown_are_what_fits() {
    for &size in SIZES {
        let mut rt = runtime_at(size);
        let phone = size.0 < 600.0;
        if phone {
            assert!(rt.find("decision-0").is_none(), "{size:?}: a phone's first view is the question");
        }
        deeper(&mut rt);
        let total = rt.state.feed.decisions().len() + 6 - rt.state.cleared;
        let want = fold::cut_for(total, ui::fit_rows(size.1, phone));
        let n = (0..total).filter(|i| rt.find(&format!("decision-{i}")).is_some()).count();
        assert_eq!(n, want, "{size:?}");
        assert_eq!(rt.find("fold-over").is_some(), want < total, "a fold only for what doesn't fit, at {size:?}");
        if phone {
            assert_eq!(n, 3);
        }
    }
}

/// Where everything fits there is nothing to toggle: no chevron, no "N more", no disclosure. On a
/// phone the fold comes back.
#[test]
fn what_fits_has_no_fold() {
    for size in [(1440.0, 900.0), (2000.0, 1200.0)] {
        let mut rt = runtime_at(size);
        open(&mut rt, "settings");
        let toggles: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| on_screen(e) && e.expanded.is_some() && e.key.as_deref() != Some("actions-more"))
            .map(|e| e.path)
            .collect();
        assert!(toggles.is_empty(), "settings at {size:?} has toggles: {toggles:?}");
        assert!(rt.elements().iter().all(|e| !e.text.as_deref().is_some_and(|t| t.ends_with(" more"))), "no \"N more\" at {size:?}");
    }
    let mut rt = runtime_at((390.0, 844.0));
    open(&mut rt, "settings");
    deeper(&mut rt);
    assert!(rt.find("fold-settings").is_some(), "a phone folds after three");
}

#[test]
fn a_folded_line_opens_its_rows() {
    let mut rt = runtime_at((1440.0, 1800.0));
    deeper(&mut rt);
    assert!(rt.find("inbox-handled").is_none(), "with room, what was handled is plain content, not a toggle");
    assert!(rt.find("fold-0").is_some(), "each kind of handled work is one line");
    assert!(rt.find("fold-0-rows").is_none());
    rt.click("fold-0");
    settle(&mut rt);
    assert!(rt.find("fold-0-rows").is_some(), "raw activity is one step away");
    assert!(rt.state.is_open("fold-0"));
}

#[test]
fn the_palette_fills_a_phone() {
    let mut rt = runtime_at((360.0, 740.0));
    rt.click("open-palette");
    settle(&mut rt);
    let r = rect(&rt, "palette").expect("palette");
    assert!(r[2] >= 359.0 && r[3] >= 739.0, "full screen: {r:?}");
}

/// Every corner is `ui::RADIUS` (owner, 2026-12-17). Only a circle (a dot) and a capsule (a bar thinner
/// than two radii) may round by half their height, and a full-screen phone sheet has square corners.
#[test]
fn every_corner_is_the_one_radius() {
    let sources = [
        ("activity.rs", include_str!("activity.rs")),
        ("fold.rs", include_str!("fold.rs")),
        ("lib.rs", include_str!("lib.rs")),
        ("ui.rs", include_str!("ui.rs")),
        ("surfaces/billing.rs", include_str!("surfaces/billing.rs")),
        ("surfaces/change.rs", include_str!("surfaces/change.rs")),
        ("surfaces/ci.rs", include_str!("surfaces/ci.rs")),
        ("surfaces/code.rs", include_str!("surfaces/code.rs")),
        ("surfaces/inbox.rs", include_str!("surfaces/inbox.rs")),
        ("surfaces/issues.rs", include_str!("surfaces/issues.rs")),
        ("surfaces/pipeline.rs", include_str!("surfaces/pipeline.rs")),
        ("surfaces/queue.rs", include_str!("surfaces/queue.rs")),
        ("surfaces/repo.rs", include_str!("surfaces/repo.rs")),
        ("surfaces/review.rs", include_str!("surfaces/review.rs")),
        ("surfaces/search.rs", include_str!("surfaces/search.rs")),
        ("surfaces/security.rs", include_str!("surfaces/security.rs")),
        ("surfaces/settings.rs", include_str!("surfaces/settings.rs")),
    ];
    let allowed = ["RADIUS)", "ui::RADIUS)", "if phone { 0.0 } else { ui::RADIUS })", "3.5)", "3.0)"];
    for (file, source) in sources {
        for (n, line) in source.lines().enumerate() {
            for (_, rest) in line.match_indices(".radius(").map(|(i, _)| ((), &line[i + ".radius(".len()..])) {
                assert!(allowed.iter().any(|a| rest.starts_with(a)), "{file}:{}: {}", n + 1, line.trim());
                if rest.starts_with("3.0)") || rest.starts_with("3.5)") {
                    assert!(
                        line.contains(".h(6.0)")
                            || line.contains("size(7.0, 7.0)")
                            || source.lines().nth(n.saturating_sub(1)).is_some_and(|l| l.contains(".h(6.0)")),
                        "{file}:{}: a half-height radius only on a dot or a 6 px bar",
                        n + 1
                    );
                }
            }
        }
    }
    assert!((ui::RADIUS - 8.0).abs() < f32::EPSILON);
}

/// Whether element `i` is drawn inside the window at all.
fn on_screen(e: &rune::ElementInfo) -> bool {
    !e.exiting && e.visible[2] > 0.5 && e.visible[3] > 0.5
}

/// Each surface at each size, and the toolbar's "More" opened.
fn each_screen(mut f: impl FnMut(&Runtime<State>, &str, (f32, f32))) {
    for &size in SIZES {
        let mut rt = runtime_at(size);
        for s in SURFACES {
            open(&mut rt, s.chunk);
            f(&rt, s.chunk, size);
            deeper(&mut rt);
            f(&rt, s.chunk, size);
            if rt.find("actions-more").is_some() && !rt.state.is_open("actions-more") {
                rt.click("actions-more");
                settle(&mut rt);
                f(&rt, s.chunk, size);
                rt.click("actions-more");
                settle(&mut rt);
            }
        }
    }
}

/// One filled button per screen (owner, 2026-12-17); the rest are quiet.
#[test]
fn at_most_one_primary_button_per_screen() {
    each_screen(|rt, chunk, size| {
        let primaries: Vec<_> =
            rt.elements().into_iter().filter(|e| on_screen(e) && e.test_id.as_deref() == Some(ui::PRIMARY_ID)).map(|e| e.path).collect();
        assert!(primaries.len() <= 1, "{chunk} at {size:?} has {} primary buttons: {primaries:?}", primaries.len());
    });
    // The chosen ones.
    let key = |size| {
        let rt = runtime_at(size);
        rt.elements().into_iter().find(|e| e.test_id.as_deref() == Some(ui::PRIMARY_ID)).and_then(|e| e.key)
    };
    assert_eq!(key((360.0, 740.0)).as_deref(), Some("decide"), "a phone's opens the choices");
    assert_eq!(key((1440.0, 900.0)).as_deref(), Some("choose-0"), "a desktop's is the recommended card");
}

fn in_x_scroll(els: &[rune::ElementInfo], mut i: usize) -> bool {
    loop {
        match els[i].parent {
            Some(p) if els[p].scroll_axes[0] => return true,
            Some(p) => i = p,
            None => return false,
        }
    }
}

/// A phone shows words, not sentences: no visible line runs past about 60 characters. Code and
/// diffs, which scroll sideways in their own box, are exempt.
#[test]
fn a_phone_shows_short_lines() {
    let mut rt = runtime_at((360.0, 740.0));
    for s in SURFACES {
        open(&mut rt, s.chunk);
        let els = rt.elements();
        for (i, e) in els.iter().enumerate() {
            let Some(text) = e.text.as_deref() else { continue };
            let mono = e.text_style.as_ref().and_then(|t| t.family.as_deref()).is_some_and(|f| f.to_lowercase().contains("mono"));
            if !on_screen(e) || mono || in_x_scroll(&els, i) {
                continue;
            }
            assert!(text.chars().count() <= 60, "{}: {:?} is {} characters", s.chunk, text, text.chars().count());
        }
    }
}

/// No list shows more rows than fit: three on a phone, what fits elsewhere.
#[test]
fn every_list_folds_after_three() {
    each_screen(|rt, chunk, size| {
        let els = rt.elements();
        let is_row = |e: &rune::ElementInfo| e.test_id.as_deref() == Some(ui::ROW_ID);
        let mut by_parent: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        for (i, e) in els.iter().enumerate() {
            if !is_row(e) || !on_screen(e) {
                continue;
            }
            let mut a = e.parent;
            let mut nested = false;
            while let Some(p) = a {
                nested |= is_row(&els[p]);
                a = els[p].parent;
            }
            if !nested && let Some(p) = els[i].parent {
                *by_parent.entry(p).or_default() += 1;
            }
        }
        for (p, n) in by_parent {
            let cap = ui::fit_rows(size.1, size.0 < 600.0).max(fold::BUDGET);
            assert!(n <= cap, "{chunk} at {size:?}: {} shows {n} rows, more than fit ({cap})", els[p].path);
        }
    });
}

/// Every control without words of its own (an icon, a dot, a mark) has a name, which is also its
/// tooltip or its accessible label.
#[test]
fn every_control_and_mark_has_a_name() {
    each_screen(|rt, chunk, size| {
        for e in rt.elements() {
            let control = e.focusable || matches!(e.role, "button" | "img" | "link" | "switch" | "tab" | "option");
            if !control || !on_screen(&e) {
                continue;
            }
            let named =
                [e.accessible_name.as_deref(), e.label.as_deref(), e.help.as_deref()].into_iter().flatten().any(|s| !s.trim().is_empty());
            assert!(named, "{chunk} at {size:?}: {} ({}) has no name", e.path, e.role);
        }
    });
}

/// A fold opens in place: the surface stays, the line says it is open, and more shows under it.
#[test]
fn every_fold_opens_in_place() {
    let mut rt = runtime_at((1440.0, 900.0));
    for s in SURFACES {
        open(&mut rt, s.chunk);
        let keys: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| on_screen(e) && e.expanded == Some(false) && e.key.as_deref() != Some("actions-more"))
            .filter_map(|e| e.key)
            .collect();
        for key in keys {
            let before: std::collections::HashSet<String> = rt.elements().into_iter().filter_map(|e| e.key).collect();
            rt.click(&key);
            settle(&mut rt);
            assert_eq!(rt.state.chunk(), s.chunk, "{key} stays on {}", s.chunk);
            let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key.as_str()) && !e.exiting).expect("still there");
            assert_eq!(e.expanded, Some(true), "{}: {key} opens", s.chunk);
            let added = rt.elements().into_iter().filter_map(|e| e.key).filter(|k| !before.contains(k)).count();
            assert!(added > 0, "{}: {key} shows more in place", s.chunk);
            rt.click(&key);
            settle(&mut rt);
        }
    }
}

#[test]
fn a_dismissed_hint_stays_dismissed() {
    let mut rt = runtime_at((390.0, 844.0));
    deeper(&mut rt);
    assert!(rt.find("hint-folding").is_some(), "the first visit explains folding once");
    rt.click("hint-folding-ok");
    settle(&mut rt);
    assert!(rt.find("hint-folding").is_none());
    open(&mut rt, "review");
    open(&mut rt, "inbox");
    deeper(&mut rt);
    assert!(rt.find("hint-folding").is_none(), "and never again");
    assert!(rt.state.hints_seen.contains(&"folding"));
}

#[test]
fn an_empty_inbox_teaches_the_way_on() {
    let mut rt = runtime_at((1440.0, 900.0));
    for _ in 0..6 {
        assert!(rt.dispatch_action("inbox.done"));
        settle(&mut rt);
    }
    assert!(rt.find("decide").is_none(), "nothing to decide, so no filled button");
    deeper(&mut rt);
    assert!(rt.find("inbox-empty").is_some(), "no decisions: one line and an action");
    rt.click("inbox-empty-go");
    settle(&mut rt);
    assert!(rt.state.is_open("inbox-handled"), "it opens what agents handled");
}

#[test]
fn the_palette_explains_concepts_and_goes_there() {
    let rows = palette_rows("fold");
    let Some(PaletteRow::Concept(i)) = rows.iter().copied().find(|r| matches!(r, PaletteRow::Concept(_))) else {
        panic!("fold is a concept")
    };
    assert_eq!(CONCEPTS[i].name, "Folding");
    assert!(palette_rows("reuse").iter().any(|r| matches!(r, PaletteRow::Concept(_))));
    assert!(!palette_rows("").iter().any(|r| matches!(r, PaletteRow::Concept(_))), "only when asked");
    let mut rt = runtime_at((1440.0, 900.0));
    open(&mut rt, "billing");
    rt.update(move |s, tx| choose(s, PaletteRow::Concept(i), tx));
    settle(&mut rt);
    assert_eq!(rt.state.chunk(), "inbox");
    assert!(rt.find("fold-0-rows").is_some() || rt.state.is_open("fold-0"), "it opens a fold to show it");
}

#[test]
fn a_sparkline_draws_one_bar_per_value_and_says_each() {
    let mut rt = runtime_at((1440.0, 900.0));
    open(&mut rt, "queue");
    let els = rt.elements();
    let (i, line) = els.iter().enumerate().find(|(_, e)| e.test_id.as_deref() == Some("sparkline")).expect("a sparkline");
    assert!(line.accessible_name.as_deref().is_some_and(|n| n.contains("latest")), "{:?}", line.accessible_name);
    let bars: Vec<_> = els.iter().filter(|e| e.parent == Some(i)).collect();
    assert!(bars.len() >= 2);
    assert!(bars.iter().all(|b| b.help.is_some() && b.rect[3] <= ui::SPARK_H + 0.5), "each bar has its value");
    assert_eq!(ui::num(14.80), "14.8");
    assert_eq!(ui::num(3.0), "3");
}

/// New decisions wait while the pointer or focus is on the list: the order holds, and "N new"
/// says what is waiting.
#[test]
fn focus_holds_the_order() {
    use activity::{Kind, Record};
    let mut rt = runtime_at((1440.0, 900.0));
    let first = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .filter(|e| on_screen(e) && e.key.as_deref().is_some_and(|k| k.starts_with("decision-")))
            .min_by(|a, b| a.rect[1].total_cmp(&b.rect[1]))
            .and_then(|e| e.key)
    };
    deeper(&mut rt);
    let before = first(&rt);
    rt.update(|s, _| s.hold(true));
    rt.update(|s, _| s.feed.apply(Record::blocked("site/500/review", "mek", Kind::Permission).title("#500 needs your review")));
    settle(&mut rt);
    assert_eq!(first(&rt), before, "held: nothing moves under the pointer");
    assert!(rt.find("inbox-new").is_some(), "\"1 new\" instead");
    rt.click("inbox-new");
    settle(&mut rt);
    assert_eq!(first(&rt).as_deref(), Some("decision-live-site/500/review"), "let go: the new one ranks in at the top");
}

#[test]
fn the_feed_flows_into_the_surfaces() {
    let mut rt = runtime_at((1440.0, 900.0));
    let mut g = live::Generator::new(9);
    let mut t = 0.0;
    while rt.state.feed.decisions().is_empty() {
        t += 1.0;
        let rs = live::Source::pull(&mut g, t);
        rt.update(move |s, _| {
            s.feed.apply_all(rs);
        });
        assert!(t < 500.0, "the generator makes decisions");
    }
    settle(&mut rt);
    deeper(&mut rt);
    assert!(rt.find("inbox-agents").is_some() || rt.state.feed.series.agents.is_empty());
    let id = rt.state.feed.decisions()[0].id.clone();
    assert!(rt.find(&format!("decision-live-{id}")).is_some(), "a new decision shows in place");
}

/// The filled button opens two to four cards; a card's evidence highlights what it cites and
/// goes back; choosing runs its action and says "Done" with Undo.
#[test]
fn a_decision_is_a_modal_of_cards_with_evidence() {
    for &size in &[(360.0, 740.0)] {
        for chunk in ["inbox", "review", "billing", "issues"] {
            let mut rt = runtime_at(size);
            open(&mut rt, chunk);
            rt.click("decide");
            settle(&mut rt);
            assert_eq!(rt.state.sheet, Some(Sheet::Choices), "{chunk} at {size:?}");
            let n = (0..5).filter(|i| rt.find(&format!("choice-{i}")).is_some()).count();
            assert!((2..=4).contains(&n), "{chunk}: {n} cards");
            rt.click("evidence-0");
            settle(&mut rt);
            let cited = rt
                .elements()
                .into_iter()
                .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("evidence-line-")) && e.help.as_deref() == Some("cited"))
                .count();
            assert!(cited >= 1, "{chunk}: the cited part is highlighted");
            rt.click("evidence-back");
            settle(&mut rt);
            assert!(rt.find("choice-0").is_some(), "back to the cards");
            rt.click("choose-0");
            settle(&mut rt);
            settle(&mut rt);
            assert_eq!(rt.state.sheet, None);
            let want = choices::question(chunk).and_then(|q| q.choices[0].action);
            assert_eq!(rt.state.ran.last().copied(), want, "{chunk}: the card's action ran");
            assert!(rt.find("toast-undo").is_some());
        }
    }
}

#[test]
fn undo_takes_back_done() {
    let mut rt = runtime_at((1440.0, 900.0));
    rt.dispatch_action("inbox.done");
    settle(&mut rt);
    assert_eq!(rt.state.cleared, 1);
    rt.click("toast-undo");
    settle(&mut rt);
    assert_eq!(rt.state.cleared, 0);
}

/// Desktop: the cards sit inline in a center column of readable width, and the right pane shows
/// the focused card's evidence and the selected item's detail. Nothing stretches.
#[test]
fn a_desktop_uses_its_width_without_stretching() {
    for size in [(1456.0, 839.0), (1440.0, 900.0), (2000.0, 1200.0)] {
        let mut rt = runtime_at(size);
        for s in SURFACES {
            open(&mut rt, s.chunk);
            for e in rt.elements() {
                let field = e.key.as_deref() == Some("search-query") || e.role == "textbox";
                let row = e.test_id.as_deref() == Some(ui::ROW_ID);
                if (field || row) && on_screen(&e) {
                    assert!(e.rect[2] <= 760.0, "{} at {size:?}: {} is {} wide", s.chunk, e.path, e.rect[2]);
                }
            }
            assert!(rt.find("detail-pane").is_some(), "{} at {size:?} has its detail pane", s.chunk);
        }
        open(&mut rt, "review");
        assert!(rt.find("choice-0").is_some() && rt.find("decide").is_none(), "cards inline, no modal");
        let pane = rect(&rt, "detail-pane").expect("pane");
        let right = size.0 - (pane[0] + pane[2]);
        assert!(right <= 0.2 * size.0, "at {size:?} the center and pane leave {right} empty on the right");
        let ev = rect(&rt, "evidence").expect("the first card's evidence is previewed");
        assert!(ev[0] >= pane[0], "in the pane");
        rt.update(|s, _| s.preview = Some(1));
        settle(&mut rt);
        let q = choices::question("review").expect("review asks");
        let shown = rt.elements().into_iter().any(|e| e.text.as_deref() == Some(q.choices[1].evidence.source));
        assert!(shown, "focusing a card previews its evidence");
        open(&mut rt, "search");
        let r = rect(&rt, "search-query").expect("query");
        assert!(r[2] <= 760.0, "the query is not stretched: {r:?}");
    }
}

/// Tablet: the cards are inline in two columns; selecting a row opens its detail as a side sheet.
#[test]
fn a_tablet_opens_detail_in_a_side_sheet() {
    let mut rt = runtime_at((768.0, 1024.0));
    open(&mut rt, "review");
    let a = rect(&rt, "choice-0").expect("card 0");
    let b = rect(&rt, "choice-1").expect("card 1");
    assert!((a[1] - b[1]).abs() < 1.0 && b[0] > a[0], "two columns: {a:?} {b:?}");
    open(&mut rt, "issues");
    assert!(rt.find("detail-sheet").is_none());
    let row = rt
        .elements()
        .into_iter()
        .find(|e| on_screen(e) && e.key.as_deref().is_some_and(|k| k.strip_prefix("issue-").is_some_and(|n| n.parse::<usize>().is_ok())))
        .and_then(|e| e.key)
        .expect("a row");
    rt.click(&row);
    settle(&mut rt);
    assert!(rt.find("detail-sheet").is_some(), "selection opens the side sheet");
    assert!(rt.find("issue-detail").is_some(), "with the selected item's detail");
    rt.click("detail-close");
    settle(&mut rt);
    assert!(rt.find("detail-sheet").is_none());
}

/// Desktop search: pointing at a result previews its file in the detail pane, the match highlighted.
#[test]
fn a_selected_search_result_previews_in_the_pane() {
    let mut rt = runtime_at((1440.0, 900.0));
    open(&mut rt, "search");
    let pane = rect(&rt, "detail-pane").expect("pane");
    let pv = rect(&rt, "search-preview").expect("the first result is previewed");
    assert!(pv[0] >= pane[0], "in the pane");
    // Pointing at a result (or focusing it) previews it; clicking opens it.
    rt.update(|s, _| s.peek(1));
    settle(&mut rt);
    let shown = rt.elements().into_iter().any(|e| e.text.as_deref() == Some("ledger · src/api/invoices.rs:88") && e.rect[0] >= pane[0]);
    assert!(shown, "the selected result is the one previewed");
}

/// The switcher shows the org's directories as a tree; "Search only" hides the tree and keeps the
/// field; an org without directories is a flat list.
#[test]
fn the_switcher_follows_the_org_and_the_person() {
    for size in [(390.0, 844.0), (1440.0, 900.0)] {
        let mut rt = runtime_at(size);
        rt.click("switch-repo");
        settle(&mut rt);
        assert!(rt.find("repo-tree").is_some(), "by directory: a tree at {size:?}");
        assert!(rt.find("repo-dir-payments").is_some() && rt.find("repo-pick-infra").is_some());
        assert!(rt.find("repo-find").is_some(), "with the field");
        rt.click("repo-nav-mode");
        settle(&mut rt);
        assert_eq!(rt.state.repo_nav, RepoNav::SearchOnly);
        assert!(rt.find("repo-tree").is_none() && rt.find("repo-dir-payments").is_none(), "search only: no tree");
        assert!(rt.find("repo-find").is_some(), "search stays");
        assert!(rt.find("repo-pick-gateway").is_some(), "recent repositories");
        rt.update(|s, _| s.repo_query = TextEdit::new("infra"));
        settle(&mut rt);
        assert!(rt.find("repo-pick-infra").is_some() && rt.find("repo-pick-ledger").is_none(), "type to find");
        rt.click("repo-pick-infra");
        settle(&mut rt);
        assert_eq!(rt.state.repo, "infra");
        assert_eq!(rt.state.recent.first().map(String::as_str), Some("infra"), "it leads the tabs");
        assert!(rt.state.recent.len() <= RECENT);
        assert_eq!((rt.state.chunk(), rt.state.level), ("repo", Scope::Repo), "it opens on its overview");
        assert!(rt.find("crumb-repo").is_some(), "and the breadcrumb names it");
        rt.update(|s, _| s.repo_nav = RepoNav::ByDirectory);
    }
    let mut rt = runtime_at((1440.0, 900.0));
    rt.update(|s, _| {
        s.org = &org::FLAT;
        s.recent = vec!["alpha".into()];
        s.repo = "alpha".into();
    });
    rt.click("switch-repo");
    settle(&mut rt);
    assert!(rt.find("repo-tree").is_none() && rt.find("repo-nav-mode").is_none(), "no directories: flat, nothing to choose");
    assert!(["alpha", "beta", "gamma"].iter().all(|r| rt.find(&format!("repo-pick-{r}")).is_some()));
}

/// Settings say where each value comes from: the org, a directory, or the repository.
#[test]
fn settings_show_where_each_value_comes_from() {
    let mut rt = runtime_at((1440.0, 900.0));
    rt.update(|s, tx| s.go_at(Scope::Repo, "settings", tx));
    settle(&mut rt);
    let label = |rt: &Runtime<State>, k: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).and_then(|e| e.label).unwrap_or_default()
    };
    assert!(label(&rt, "setting-review.required").contains("from payments/"), "{}", label(&rt, "setting-review.required"));
    rt.click("settings-group-3");
    settle(&mut rt);
    assert!(label(&rt, "setting-ci.machine").contains("set here"));
    assert!(label(&rt, "setting-billing.limit").contains("from org"));
}

/// The breadcrumb names org, directory and repository, each a way to its scope; with
/// directories hidden it skips them and the switcher searches.
#[test]
fn the_breadcrumb_switches_with_directories_shown_and_hidden() {
    let mut rt = runtime_at((1440.0, 900.0));
    rt.update(|s, tx| s.go_at(Scope::Repo, "repo", tx));
    settle(&mut rt);
    assert!(rt.find("crumb-org").is_some() && rt.find("crumb-dir-payments").is_some() && rt.find("crumb-repo").is_some());
    rt.click("crumb-dir-payments");
    settle(&mut rt);
    assert_eq!((rt.state.chunk(), rt.state.level, rt.state.dir.as_str()), ("dir", Scope::Dir, "payments"));
    assert!(mek_ux::tabs(Scope::Dir).all(|tb| rt.find(&format!("tab-{}", tb.chunk)).is_some()), "the directory's tabs");
    rt.click("crumb-org");
    settle(&mut rt);
    assert_eq!((rt.state.chunk(), rt.state.level), ("org", Scope::Org));
    rt.update(|s, tx| {
        s.repo_nav = RepoNav::SearchOnly;
        s.go_at(Scope::Repo, "code", tx);
    });
    settle(&mut rt);
    assert!(rt.find("crumb-dir-payments").is_none(), "hidden directories stay out of the breadcrumb");
    rt.click("switch-repo");
    settle(&mut rt);
    assert!(rt.find("repo-tree").is_none() && rt.find("repo-find").is_some(), "the switcher searches");
    rt.click("repo-pick-gateway");
    settle(&mut rt);
    assert_eq!((rt.state.repo.as_str(), rt.state.chunk()), ("gateway", "code"), "a repository's tab stays as the repository changes");
}

/// Every tab at every scope opens its surface, at that scope, at every size.
#[test]
fn every_tab_opens_its_surface() {
    for &size in &[(390.0, 844.0), (1440.0, 900.0)] {
        let mut rt = runtime_at(size);
        for tb in mek_ux::TABS {
            rt.update(move |s, tx| {
                s.dir = "payments".into();
                s.go_at(tb.scope, tb.chunk, tx);
            });
            settle(&mut rt);
            assert_eq!((rt.state.chunk(), rt.state.level), (tb.chunk, tb.scope));
            assert!(rt.find(tb.chunk).is_some(), "{:?} {} draws at {size:?}", tb.scope, tb.title);
            if size.0 >= 600.0 {
                assert!(rt.find(&format!("tab-{}", tb.chunk)).is_some(), "its tab shows");
            }
        }
    }
}

/// Instant by default: nothing in the app tweens, fades, springs or binds a `Live` value except
/// the `delight` moments (a source scan, as for the one radius).
#[test]
fn only_delight_moves() {
    const MOTION: &[&str] = &[
        "Live<",
        "Live::",
        ".transition(",
        "Transition::",
        "Tween",
        "animated_changes",
        "Spring::new",
        "live_w",
        "live_scale",
        "live_opacity",
        ".looping(",
        ".cycle(",
        "enter_delay",
    ];
    let mut files: Vec<std::path::PathBuf> = vec![
        "src/lib.rs".into(),
        "src/ui.rs".into(),
        "src/fold.rs".into(),
        "src/live.rs".into(),
        "src/choices.rs".into(),
        "src/org.rs".into(),
        "src/activity.rs".into(),
        "src/surfaces.rs".into(),
    ];
    for e in std::fs::read_dir("src/surfaces").expect("surfaces") {
        files.push(e.expect("entry").path());
    }
    for f in files {
        let text = std::fs::read_to_string(&f).expect("source");
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for m in MOTION {
                assert!(!code.contains(m), "{}:{}: {m} outside delight.rs: `{}`", f.display(), n + 1, line.trim());
            }
        }
    }
    let lib = std::fs::read_to_string("src/lib.rs").expect("lib");
    assert!(lib.contains(".instant_changes()") && lib.contains(".instant_entrances()"), "the root lands every change at once");
}

/// A navigation is fully drawn on the first frame after it: nothing fades in or out.
#[test]
fn a_navigation_draws_its_final_state_on_the_first_frame() {
    let mut rt = runtime_at((1440.0, 900.0));
    open(&mut rt, "review");
    open(&mut rt, "inbox");
    for (level, chunk) in [(Scope::Change, "review"), (Scope::You, "inbox"), (Scope::Change, "review")] {
        rt.update(move |s, tx| s.go_at(level, chunk, tx));
        rt.frame(DT);
        let els = rt.elements();
        assert!(els.iter().any(|e| e.key.as_deref() == Some(chunk) && !e.exiting), "{chunk} on the first frame");
        let words = els
            .iter()
            .filter(|e| on_screen(e) && e.path.contains(&format!("/{chunk}/")) && e.text.as_deref().is_some_and(|t| !t.trim().is_empty()))
            .count();
        assert!(words >= 3, "{chunk}: the first frame has its text ({words} texts)");
        let leaving: Vec<_> = els.iter().filter(|e| e.exiting).map(|e| e.path.clone()).collect();
        assert!(leaving.is_empty(), "nothing fades out: {leaving:?}");
    }
    // Sheets and folds too.
    rt.update(|s, _| s.toggle_open("inbox-deeper"));
    rt.frame(DT);
    assert!(rt.elements().iter().all(|e| !e.exiting));
}

/// Each moment is marked, shows briefly, goes, and never shows under reduced motion.
#[test]
fn delight_is_brief_and_respects_reduced_motion() {
    for (id, chunk, m) in [("change.merge", "change", delight::Moment::Merged), ("billing.limit", "billing", delight::Moment::LimitRaised)]
    {
        let mut rt = runtime_at((1440.0, 900.0));
        open(&mut rt, chunk);
        assert!(rt.dispatch_action(id));
        rt.frame(DT);
        assert_eq!(rt.state.delight.map(|d| d.0), Some(m));
        assert!(rt.find("delight").is_some(), "{m:?} shows");
        rt.update(|s, _| {
            s.now += delight::SHOWS_FOR + 0.01;
            delight::expire(s);
        });
        rt.frame(DT);
        assert!(rt.find("delight").is_none(), "{m:?} goes after a moment");
        rt.update(|s, _| s.reduced = true);
        assert!(rt.dispatch_action(id));
        rt.frame(DT);
        assert!(rt.find("delight").is_none(), "{m:?}: reduced motion shows nothing");
    }
    // The inbox reaching zero is a moment too.
    let mut rt = runtime_at((1440.0, 900.0));
    for _ in 0..surfaces::INBOX_FIXED {
        assert!(rt.dispatch_action("inbox.done"));
        rt.frame(DT);
    }
    assert_eq!(rt.state.delight.map(|d| d.0), Some(delight::Moment::InboxZero));
}

/// A live update to one row rebuilds that row only.
#[test]
fn a_live_update_rebuilds_only_its_row() {
    use std::sync::atomic::Ordering;
    let mut rt = runtime_at((1440.0, 2000.0));
    let recs: Vec<activity::Record> = (0..3)
        .map(|i| activity::Record::blocked(&format!("ledger/{i}/review"), "mek", activity::Kind::Question).title(&format!("Decide {i}")))
        .collect();
    rt.update(move |s, _| {
        s.feed.apply_all(recs);
    });
    settle(&mut rt);
    deeper(&mut rt);
    settle(&mut rt);
    let before = surfaces::inbox::LIVE_BUILDS.load(Ordering::Relaxed);
    rt.update(|s, _| {
        s.feed.apply_all(vec![activity::Record::blocked("ledger/1/review", "mek", activity::Kind::Question).title("Decide 1, again")]);
    });
    rt.frame(DT);
    let built = surfaces::inbox::LIVE_BUILDS.load(Ordering::Relaxed) - before;
    assert_eq!(built, 1, "one record changed, one row rebuilt");
}

/// How long a navigation's frame takes, per surface: `cargo test --release nav_cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn nav_cost() {
    let mut rt = runtime_at((1456.0, 839.0));
    for s in SURFACES {
        open(&mut rt, s.chunk);
    }
    let mut all = Vec::new();
    for _ in 0..5 {
        for s in SURFACES {
            let chunk = s.chunk;
            let t = std::time::Instant::now();
            rt.update(move |s, tx| s.go_chunk(chunk, tx));
            rt.frame(DT);
            all.push((chunk, t.elapsed().as_secs_f64() * 1000.0));
        }
    }
    let mut by: Vec<(&str, f64)> =
        SURFACES.iter().map(|s| (s.chunk, all.iter().filter(|a| a.0 == s.chunk).map(|a| a.1).fold(f64::MAX, f64::min))).collect();
    by.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (c, ms) in by {
        println!("{c:10} {ms:6.2} ms");
    }
    let t = std::time::Instant::now();
    for _ in 0..60 {
        rt.frame(DT);
    }
    println!("idle frame {:.3} ms", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
}

/// Once every chunk is in, each surface's text is laid out ahead, one per idle turn, and the
/// open surface stays as it was.
#[test]
fn idle_turns_lay_out_every_surface_ahead() {
    let mut rt = runtime_at((1456.0, 839.0));
    for _ in 0..SURFACES.len() * 4 {
        rt.update(|_, tx| tx.wake_after(std::time::Duration::ZERO));
        rt.frame(0.06);
    }
    assert_eq!(rt.state.ahead, SURFACES.len(), "every surface was laid out ahead");
    assert_eq!(rt.state.chunk(), "inbox");
    assert!(rt.find("inbox").is_some());
}

/// The inbox at a desktop: the cards answer the focused decision; every other decision is a row
/// that opens on click, with no button of its own, and the routing facts are a step deeper.
#[test]
fn the_inbox_has_one_set_of_verbs() {
    let mut rt = runtime_at((1456.0, 839.0));
    open(&mut rt, "inbox");
    let els = rt.elements();
    assert!(els.iter().all(|e| !e.key.as_deref().is_some_and(|k| k.starts_with("verb-"))), "no verb button on a row");
    assert!(rt.find("actions-more").is_none(), "no Actions button beside the primary");
    assert!(rt.find("inbox-routing-body").is_none(), "routing is one level deeper");
}

/// Where everything fits, nothing is folded, so no hint explains folding.
#[test]
fn a_roomy_inbox_has_no_folding_hint() {
    let mut rt = runtime_at((1456.0, 839.0));
    open(&mut rt, "inbox");
    deeper(&mut rt);
    assert!(rt.find("hint-folding").is_none());
}

/// A navigation draws and rests: no frame after it is still moving anything.
#[test]
fn a_navigation_asks_for_one_frame() {
    let mut rt = runtime_at((1456.0, 839.0));
    for _ in 0..SURFACES.len() * 4 {
        rt.update(|_, tx| tx.wake_after(std::time::Duration::ZERO));
        rt.frame(0.06);
    }
    for chunk in ["changes", "issues", "repos", "agents", "inbox"] {
        rt.update(move |s, tx| s.go_chunk(chunk, tx));
        let mut busy = Vec::new();
        for _ in 0..30 {
            busy.push(rt.frame(DT));
        }
        let more = busy.iter().filter(|b| **b).count();
        assert_eq!(more, 0, "{chunk}: {more} frames still moving after it");
    }
}
