//! What was just pointed at: a quiet tint behind it, for a moment.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::animation::ease_in_out_cubic;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, EntityId, Task, TestSupportExt as _, Window, div};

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
/// tint plays again. The tint of one plays once, from when it is first drawn, whatever draws it
/// and whether it is drawn all along: come back to (its tab, its place in a list, a thread folded
/// around it), it is where that time has it, or gone. With reduced motion, the tint stays as long,
/// then goes in one step.
// gpui's animations start over with each element drawing them, so this one keeps its own time.
#[derive(Clone, Default)]
pub struct Highlight(Rc<RefCell<Play>>);

/// The one play of a [`Highlight`]'s tint.
#[derive(Default)]
struct Play {
    /// When it was first drawn.
    started: Option<Instant>,
    /// Draws the view again once the tint, still until then, changes.
    wake: Option<(EntityId, Task<()>)>,
}

impl std::fmt::Debug for Highlight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Highlight")
            .field("started", &self.0.borrow().started)
            .finish_non_exhaustive()
    }
}

impl Highlight {
    /// Something pointed at now.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The tint, under the content of the element `id`: its first child. It reaches as far out of
    /// it on each side, so its content stays where it is, in line with its neighbours'.
    pub(crate) fn under(&self, id: &ElementId, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let now = cx.background_executor().now();
        let started = *self.0.borrow_mut().started.get_or_insert(now);
        let played = now.saturating_duration_since(started);
        if played >= HOLD + FADE {
            return None;
        }
        let still = if cx.reduce_motion() { HOLD + FADE } else { HOLD };
        let opacity = if let Some(left) = still.checked_sub(played).filter(|left| !left.is_zero()) {
            self.draw_in(left, window, cx);
            1.
        } else {
            window.request_animation_frame();
            1. - ease_in_out_cubic(played.saturating_sub(HOLD).div_duration_f32(FADE))
        };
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
            .bg(cx.surfaces().pointed)
            .opacity(opacity);
        Some(tint.into_any_element())
    }

    /// Draws the current view again in `left`, unless that is already to come: no frame is drawn
    /// while the tint is still.
    fn draw_in(&self, left: Duration, window: &Window, cx: &App) {
        let view = window.current_view();
        if self.0.borrow().wake.as_ref().is_some_and(|(woken, _)| *woken == view) {
            return;
        }
        let play = Rc::downgrade(&self.0);
        let wake = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(left).await;
            // The window may be closed by now: nothing is left to draw.
            let _ = cx.update(|_, cx| {
                if let Some(play) = play.upgrade() {
                    play.borrow_mut().wake = None;
                    cx.notify(view);
                }
            });
        });
        self.0.borrow_mut().wake = Some((view, wake));
    }
}
