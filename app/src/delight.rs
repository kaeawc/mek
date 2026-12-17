//! The only motion in the app: a few moments worth a smile (owner, 2026-12-17). Everything else
//! changes in the next frame, with no tween or fade (`ui::instant`). Each moment is brief, can be
//! dismissed with a click, never blocks input, and stays still under Reduce Motion.

use rune::{Anim, El, Spring, Transition, Tx, row};

use crate::State;
use crate::ui::{self, Pal, t};

/// A moment worth marking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// A change merged, or landed green.
    Merged,
    /// main went back to green after red.
    MainGreen,
    /// The inbox reached zero decisions.
    InboxZero,
    /// The first green run after a repository was added.
    FirstGreen,
    /// A raise of the limit was approved.
    LimitRaised,
}

/// Every moment, and what it says: the whole list, so it stays deliberate.
pub const MOMENTS: &[(Moment, &str)] = &[
    (Moment::Merged, "Merged"),
    (Moment::MainGreen, "main is green again"),
    (Moment::InboxZero, "Nothing needs you"),
    (Moment::FirstGreen, "First green run"),
    (Moment::LimitRaised, "Limit raised"),
];

/// The moment's width, fixed so arriving words shift nothing.
const WIDE: f32 = 240.0;

/// How long a moment shows, in seconds: brief.
pub const SHOWS_FOR: f64 = 0.6;

/// The words for a moment.
pub fn line(m: Moment) -> &'static str {
    MOMENTS.iter().find(|(x, _)| *x == m).map_or("", |(_, l)| l)
}

/// Marks moment `m` now; with reduced motion, nothing is marked.
pub fn mark(s: &mut State, m: Moment, reduced: bool, tx: &mut Tx) {
    if reduced {
        return;
    }
    s.delight = Some((m, s.now));
    tx.wake_after(std::time::Duration::from_secs_f64(SHOWS_FOR));
}

/// Lets a moment go once it has shown for `SHOWS_FOR`.
pub fn expire(s: &mut State) -> bool {
    match s.delight {
        Some((_, at)) if s.now - at >= SHOWS_FOR => {
            s.delight = None;
            true
        }
        _ => false,
    }
}

/// The moment on screen: a check that pops in with a soft green glow, and its words. It sits
/// over the top of the content, takes no input but a click that dismisses it, and is drawn only
/// when motion is allowed.
pub fn view(s: &State, reduced: bool, p: &Pal) -> Option<El> {
    let (m, _) = s.delight?;
    if reduced {
        return None;
    }
    let pop = Spring::new(0.35, 0.2);
    Some(
        // Placed over the top of the content, centered, so it shifts nothing and covers little.
        {
            row()
                .key("delight")
                .role("status")
                .label(line(m))
                .absolute(((ui::width() - WIDE) / 2.0).max(0.0), 64.0)
                .w(WIDE)
                .h(40.0)
                .justify_center()
                .px(ui::sp::X4)
                .gap(ui::sp::X2)
                .center_y()
                .radius(ui::RADIUS)
                .fill(p.ok.alpha(0.16))
                .border(1.0, p.ok.alpha(0.5))
                .animated_changes()
                .transition(Transition::scale(0.85).combined(Transition::opacity()))
                .transition_motion(pop, Anim::INSTANT)
                .on_press(|s: &mut State| s.delight = None)
                .child(t("✓", ui::strong(), p.ok))
                .child(t(line(m), ui::label(), p.ink))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_moment_is_listed_once_with_words() {
        let all = [Moment::Merged, Moment::MainGreen, Moment::InboxZero, Moment::FirstGreen, Moment::LimitRaised];
        assert_eq!(MOMENTS.len(), all.len());
        for m in all {
            assert_eq!(MOMENTS.iter().filter(|(x, _)| *x == m).count(), 1, "{m:?}");
            assert!(!line(m).is_empty());
        }
    }
}
