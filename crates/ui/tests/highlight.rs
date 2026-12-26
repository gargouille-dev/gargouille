//! A comment pointed at (`Highlight`): a tint that holds, then fades to nothing, once, around the
//! comment so that nothing in it moves; the comment is said to be the one pointed at. Without
//! motion, the same tint for as long, gone in one step.

use std::rc::Rc;
use std::time::Duration;

use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{Comment, Highlight, Label, ReviewThread, ReviewThreadLabels};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Bounds, Context, ElementId, Entity, Pixels, Role, SharedString, TestAppContext, VisualTestContext, Window, div,
};

const SAID: &str = "The comment the link leads to";

/// Two comments, one under the other, the second one maybe pointed at.
struct Comments {
    highlight: Option<Highlight>,
    shown: bool,
    folded: bool,
    size: ControlSize,
}

impl Render for Comments {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let comment = |id: &'static str| {
            Comment::new(id, "Ada Lovelace")
                .size(self.size)
                .folded(self.folded)
                .on_fold("Show the comment", "Fold the comment", |_, _, _| {})
                .excerpt("Could this be shorter?")
                .body(Label::new("Could this be shorter?").id((ElementId::from(id), "body")))
                .footer(Label::new("Approved").id((ElementId::from(id), "footer")))
        };
        let pointed = comment("pointed");
        div()
            .p(Space::Xl)
            .flex()
            .flex_col()
            .gap(Space::Md)
            .child(comment("other"))
            .when(self.shown, |column| {
                column.child(match &self.highlight {
                    Some(highlight) => pointed.highlighted(highlight, SAID),
                    None => pointed,
                })
            })
    }
}

fn comments(cx: &mut TestAppContext, reduce_motion: bool) -> (Entity<Comments>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
        cx.set_reduce_motion(reduce_motion);
    });
    let (comments, cx) = cx.add_window_view(|_, _| Comments {
        highlight: None,
        shown: true,
        folded: false,
        size: ControlSize::Sm,
    });
    cx.update(|window, cx| window.render_frame(cx));
    (comments, cx)
}

/// Changes the comments, then draws them once.
fn change(comments: &Entity<Comments>, cx: &mut VisualTestContext, change: impl FnOnce(&mut Comments)) {
    cx.update(|window, cx| {
        comments.update(cx, |comments, cx| {
            change(comments);
            cx.notify();
        });
        window.render_frame(cx);
    });
}

fn point_at(comments: &Entity<Comments>, cx: &mut VisualTestContext) {
    change(comments, cx, |comments| comments.highlight = Some(Highlight::new()));
}

/// Lets time pass, then draws a frame: the tint's end is a frame of its own.
fn wait(cx: &mut VisualTestContext, time: Duration) {
    cx.executor().advance_clock(time);
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    });
}

/// Where the tint of the comment pointed at is, if it is drawn.
fn tint(cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    cx.update(|window, _| {
        window
            .try_find((ElementId::from("pointed"), "tint"))
            .map(|tint| tint.bounds())
    })
}

/// How many frames the window asks for next, once those it asked for are drawn.
fn frames(cx: &mut VisualTestContext) -> usize {
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        window.simulate_next_frame(cx)
    })
}

const HALF: Duration = Duration::from_millis(1250);
const LONG: Duration = Duration::from_secs(10);

#[gpui_kit::test]
fn the_tint_holds_then_fades_to_nothing(cx: &mut TestAppContext) {
    let (comments, cx) = comments(cx, false);
    assert!(tint(cx).is_none(), "not pointed at");
    point_at(&comments, cx);
    assert!(tint(cx).is_some());
    assert_eq!(frames(cx), 0, "it holds: no frame drawn for nothing");
    wait(cx, HALF + Duration::from_millis(600));
    assert!(tint(cx).is_some());
    assert!(frames(cx) > 0, "it fades");
    wait(cx, LONG);
    assert!(tint(cx).is_none(), "nothing is left");
    assert_eq!(frames(cx), 0, "at rest, it asks for no frame");
}

#[gpui_kit::test]
fn pointed_at_again_the_tint_plays_again(cx: &mut TestAppContext) {
    let (comments, cx) = comments(cx, false);
    point_at(&comments, cx);
    wait(cx, LONG);
    wait(cx, LONG);
    assert!(tint(cx).is_none());
    point_at(&comments, cx);
    assert!(tint(cx).is_some(), "again, from its start");
    // Again while it holds: from its start too, so it holds on where the first one would fade.
    wait(cx, HALF);
    point_at(&comments, cx);
    wait(cx, HALF);
    assert!(tint(cx).is_some());
    assert_eq!(frames(cx), 0, "it holds");
}

#[gpui_kit::test]
fn a_tint_seen_doesnt_play_again_when_the_comment_comes_back(cx: &mut TestAppContext) {
    for reduce_motion in [false, true] {
        let (comments, cx) = comments(cx, reduce_motion);
        point_at(&comments, cx);
        wait(cx, LONG);
        wait(cx, LONG);
        // Its tab left, then come back to.
        change(&comments, cx, |comments| comments.shown = false);
        change(&comments, cx, |comments| comments.shown = true);
        assert!(tint(cx).is_none(), "nothing was pointed at again");
    }
}

/// Left while it plays (another tab, a list scrolled), it plays on: it never starts over.
#[gpui_kit::test]
fn a_tint_left_midway_goes_on_from_where_time_has_it(cx: &mut TestAppContext) {
    for reduce_motion in [false, true] {
        let (comments, cx) = comments(cx, reduce_motion);
        let show = |cx: &mut VisualTestContext, shown| change(&comments, cx, |comments| comments.shown = shown);
        point_at(&comments, cx);
        wait(cx, HALF);
        show(cx, false);
        cx.executor().advance_clock(LONG);
        show(cx, true);
        assert!(tint(cx).is_none(), "its time went by while it was not drawn");

        // Back before its end: what is left of it, no more.
        point_at(&comments, cx);
        wait(cx, HALF);
        show(cx, false);
        show(cx, true);
        assert!(tint(cx).is_some());
        assert_eq!(frames(cx), 0, "it still holds");
        cx.executor().advance_clock(Duration::from_millis(1300));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        assert!(tint(cx).is_none(), "gone when it would have been");
    }
}

#[gpui_kit::test]
fn without_motion_the_tint_stays_as_long_then_goes_in_one_step(cx: &mut TestAppContext) {
    let (comments, cx) = comments(cx, true);
    point_at(&comments, cx);
    assert!(tint(cx).is_some(), "the same tint");
    wait(cx, HALF);
    assert!(tint(cx).is_some());
    // Where it would be fading, with motion.
    wait(cx, Duration::from_millis(1150));
    assert!(tint(cx).is_some());
    assert_eq!(frames(cx), 0, "it doesn't fade");
    // Its end draws the comment again by itself: nothing else does here.
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(tint(cx).is_none(), "gone at once");
    point_at(&comments, cx);
    assert!(tint(cx).is_some(), "pointed at again, it shows again");
}

#[gpui_kit::test]
fn it_is_said_to_assistive_technology(cx: &mut TestAppContext) {
    let (comments, cx) = comments(cx, false);
    let said = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            let comment = window.find("pointed");
            assert_eq!(comment.role(), Some(Role::Comment));
            assert_eq!(comment.label(), Some("Ada Lovelace"), "its name stays its author's");
            comment.description().map(str::to_owned)
        })
    };
    assert_eq!(said(cx), None);
    point_at(&comments, cx);
    assert_eq!(said(cx).as_deref(), Some(SAID));
    wait(cx, LONG);
    assert_eq!(said(cx).as_deref(), Some(SAID), "it is still the one pointed at");
    change(&comments, cx, |comments| comments.folded = true);
    assert_eq!(said(cx).as_deref(), Some(SAID), "folded too");
}

#[gpui_kit::test]
fn it_moves_nothing_and_goes_around_the_comment(cx: &mut TestAppContext) {
    let (comments, cx) = comments(cx, false);
    for size in [ControlSize::Sm, ControlSize::Md] {
        for folded in [false, true] {
            change(&comments, cx, |comments| {
                comments.size = size;
                comments.folded = folded;
                comments.highlight = None;
            });
            let places = |cx: &mut VisualTestContext| {
                cx.update(|window, _| {
                    ["other", "pointed"].map(|id| {
                        let id = ElementId::from(id);
                        let parts = ["avatar", "toggle", "body", "footer"]
                            .map(|part| window.try_find((id.clone(), part)).map(|part| part.bounds()));
                        (window.find(id).bounds(), parts)
                    })
                })
            };
            let before = places(cx);
            point_at(&comments, cx);
            assert_eq!(places(cx), before, "{size:?}, folded: {folded}");
            let [(other, _), (pointed, _)] = before;
            let tint = tint(cx).expect("drawn");
            let out = [
                pointed.left() - tint.left(),
                tint.right() - pointed.right(),
                pointed.top() - tint.top(),
                tint.bottom() - pointed.bottom(),
            ];
            assert!(out[0] > Pixels::ZERO, "around the comment");
            assert_eq!(out, [out[0]; 4], "as far on every side");
            assert!(tint.top() >= other.bottom(), "not over its neighbour");
        }
    }
}

/// A review's thread of three comments, the second one maybe pointed at.
struct Thread {
    highlight: Option<Highlight>,
    collapsed: bool,
    resolved: bool,
}

impl Render for Thread {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let comments = ["first", "pointed", "last"].map(|id| {
            let comment = Comment::new(id, "Ada Lovelace").body(Label::new("Could this be shorter?"));
            match &self.highlight {
                Some(highlight) if id == "pointed" => comment.highlighted(highlight, SAID),
                _ => comment,
            }
        });
        let thread = ReviewThread::new("thread", "Thread on lib.rs line 12", thread_labels())
            .excerpt("Could this be shorter?")
            .collapsed(self.collapsed)
            .resolved(self.resolved)
            .on_toggle(|_, _, _| {})
            .on_reply(|_, _| {});
        div()
            .p(Space::Xl)
            .child(comments.into_iter().fold(thread, ReviewThread::comment))
    }
}

fn thread_labels() -> ReviewThreadLabels {
    let count: Rc<dyn Fn(usize) -> SharedString> = Rc::new(|count| format!("{count}").into());
    ReviewThreadLabels {
        pending: "Pending".into(),
        resolved: "Resolved".into(),
        reply: "Reply".into(),
        resolve: "Resolve".into(),
        unresolve: "Unresolve".into(),
        edit: "Edit".into(),
        delete: "Delete".into(),
        comments: count.clone(),
        replies: count.clone(),
        more_replies: count,
        folded: Rc::new(|label, _| format!("{label}, folded").into()),
    }
}

#[gpui_kit::test]
fn a_reviews_thread_highlights_its_comment_or_its_line_when_folded(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (thread, cx) = cx.add_window_view(|_, _| Thread {
        highlight: None,
        collapsed: false,
        resolved: false,
    });
    let head = ElementId::NamedChild(std::sync::Arc::new("thread".into()), "head".into());
    for (collapsed, resolved) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("folded: {collapsed}, resolved: {resolved}");
        let draw = |cx: &mut VisualTestContext, highlight: Option<Highlight>| {
            cx.update(|window, cx| {
                thread.update(cx, |thread, cx| {
                    *thread = Thread {
                        highlight,
                        collapsed,
                        resolved,
                    };
                    cx.notify();
                });
                window.render_frame(cx);
            });
        };
        let places = |cx: &mut VisualTestContext| {
            cx.update(|window, _| {
                ["thread", "first", "pointed", "last"]
                    .map(ElementId::from)
                    .into_iter()
                    .chain([head.clone()])
                    .map(|id| window.try_find(id).map(|part| part.bounds()))
                    .collect::<Vec<_>>()
            })
        };
        // Folded, the comment isn't drawn: its thread's line stands for it.
        let shown = if collapsed { head.clone() } else { "pointed".into() };
        let other = if collapsed {
            ElementId::from("pointed")
        } else {
            head.clone()
        };
        draw(cx, None);
        let before = places(cx);
        cx.update(|window, _| {
            assert_eq!(window.find(shown.clone()).description(), None, "{what}");
        });
        draw(cx, Some(Highlight::new()));
        assert_eq!(places(cx), before, "{what}: nothing moves");
        cx.update(|window, _| {
            assert_eq!(window.find(shown.clone()).description(), Some(SAID), "{what}");
            let frame = window.find("thread").bounds();
            let around = window.find(shown.clone()).bounds();
            let tint = window.find((shown.clone(), "tint")).bounds();
            assert!(tint.contains(&around.origin) && tint.right() > around.right(), "{what}");
            assert!(
                tint.left() >= frame.left()
                    && tint.right() <= frame.right()
                    && tint.top() >= frame.top()
                    && tint.bottom() <= frame.bottom(),
                "{what}: {tint:?} in its thread's frame {frame:?}"
            );
            assert!(window.try_find((other, "tint")).is_none(), "{what}: once");
        });
    }
}
