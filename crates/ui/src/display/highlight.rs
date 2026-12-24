//! What was just pointed at: a quiet tint behind it, for a moment.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::base::animation::ease_in_out_cubic;
use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnimationExt as _, AnyElement, App, ElementId, Task, TestSupportExt as _, Window, div};

use crate::theme::ActiveSurfaces as _;
use crate::tokens::{Radius, Space};

/// How long the tint stays whole, for the eye to find it.
const HOLD: Duration = Duration::from_millis(1600);

/// How long it then takes to go.
const FADE: Duration = Duration::from_millis(900);

/// One time something was pointed at, as by a click on a link to it: what draws it
/// ([`Comment::highlighted`](crate::Comment::highlighted)) has a quiet tint behind it, which holds
/// a moment, then fades out to nothing.
///
/// Its owner makes a new one each time the user points, the same thing again included, and the
/// tint plays again. The tint of one plays once: drawn again later (its tab left and come back
/// to), it has none. With reduced motion, the tint stays as long, then goes in one step.
#[derive(Clone)]
pub struct Highlight {
    /// Which time it is: another one starts its own animation.
    time: u64,
    tint: Rc<RefCell<Tint>>,
}

/// Where the tint of a [`Highlight`] is in its one play.
enum Tint {
    /// Not at its end yet, which its animation will tell.
    Shown,
    /// Shown without motion, until this ends.
    Still(#[expect(dead_code, reason = "held for its drop, which would cancel it")] Task<()>),
    /// Gone.
    Over,
}

impl Default for Highlight {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Highlight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Highlight")
            .field("time", &self.time)
            .field("over", &self.is_over())
            .finish_non_exhaustive()
    }
}

impl Highlight {
    /// Something pointed at now.
    #[must_use]
    pub fn new() -> Self {
        static TIMES: AtomicU64 = AtomicU64::new(0);
        Self {
            time: TIMES.fetch_add(1, Ordering::Relaxed),
            tint: Rc::new(RefCell::new(Tint::Shown)),
        }
    }

    fn is_over(&self) -> bool {
        matches!(*self.tint.borrow(), Tint::Over)
    }

    /// The tint, under the content of the element `id`: its first child. It reaches as far out of
    /// it on each side, so its content stays where it is, in line with its neighbours'.
    pub(crate) fn under(&self, id: &ElementId, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        if self.is_over() {
            return None;
        }
        let out = Space::Sm.negative();
        let tint = div()
            .id((id.clone(), "tint"))
            .test_support()
            .absolute()
            .top(out)
            .bottom(out)
            .left(out)
            .right(out)
            .rounded(Radius::Lg.get(cx))
            .bg(cx.surfaces().pointed);
        // gpui's animations are at their end from the start without motion, which would be no tint
        // at all: a timer ends this one instead.
        if cx.reduce_motion() {
            self.end_later(window, cx);
            return Some(tint.into_any_element());
        }
        let play = self.tint.clone();
        let tint = tint.with_animations(
            ElementId::NamedInteger("tint".into(), self.time),
            vec![
                // One step: it asks for no frame until its end.
                Animation::new(HOLD).with_steps(1),
                Animation::new(FADE).with_easing(ease_in_out_cubic),
            ],
            move |tint, part, gone| {
                if part == 0 {
                    return tint;
                }
                if gone >= 1. {
                    *play.borrow_mut() = Tint::Over;
                }
                tint.opacity(1. - gone)
            },
        );
        Some(tint.into_any_element())
    }

    /// Without motion: takes the tint away once it was shown as long as with it.
    fn end_later(&self, window: &mut Window, cx: &mut App) {
        if !matches!(*self.tint.borrow(), Tint::Shown) {
            return;
        }
        let (tint, view) = (Rc::downgrade(&self.tint), window.current_view());
        let end = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(HOLD + FADE).await;
            // The window may be closed by now: nothing is left to draw.
            let _ = cx.update(|_, cx| {
                if let Some(tint) = tint.upgrade() {
                    *tint.borrow_mut() = Tint::Over;
                    cx.notify(view);
                }
            });
        });
        *self.tint.borrow_mut() = Tint::Still(end);
    }
}
