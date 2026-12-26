//! A change under review brings a thread into view (`ReviewDiffState::scroll_to_thread`): on either
//! side, in one column and side by side, whatever hid it, asked for before or after it is laid
//! out; it stays in view while what is around it comes in, and never against the user.

#![expect(clippy::disallowed_methods, reason = "a test's geometry, in pixels")]

use std::rc::Rc;
use std::time::Duration;

use gargouille_model::{FileStatus, Side};
use gargouille_ui::{
    Comment, Highlight, ReviewDiff, ReviewDiffLabels, ReviewDiffState, ReviewFile, ReviewLine, ReviewPlace,
    ReviewThread, ReviewThreadLabels,
};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Bounds, Context, ElementId, Entity, Focusable as _, Pixels, ScrollDelta, SharedString, TestAppContext,
    VisualTestContext, Window, div, point, px,
};

/// The height of the pane the change is in.
const HEIGHT: f32 = 400.;

/// What a file's header takes at the top.
const HEADER: f32 = 34.;

/// A thread's own frame and the padding around it, between it and what it is under.
const AROUND: f32 = 20.;

/// A line of code.
const LINE: f32 = 20.;

/// The ids of a thread's replies.
const REPLIES: [&str; 3] = ["reply-0", "reply-1", "reply-2"];

const LIB: &str = "src/lib.rs";
const LOGO: &str = "assets/logo.png";
const MAIN: &str = "src/main.rs";

/// A file of 300 lines, every tenth one changed but from 100 to 200: unchanged, so folded.
fn long_file(path: &'static str) -> ReviewFile {
    use std::fmt::Write as _;
    let mut hunk = String::from("@@ -1,300 +1,300 @@\n");
    for line in 1..=300 {
        if line % 10 == 0 && !(100..=200).contains(&line) {
            let _ = writeln!(hunk, "-let old = {line};\n+let new = {line};");
        } else {
            let _ = writeln!(hunk, " let same = {line};");
        }
    }
    ReviewFile::new(path, FileStatus::Modified, hunk)
}

fn files() -> Vec<ReviewFile> {
    vec![
        long_file(LIB),
        ReviewFile::not_shown(LOGO, FileStatus::Added, "Binary file, not shown"),
        long_file(MAIN),
    ]
}

fn line(path: &'static str, side: Side, line: u32) -> ReviewPlace {
    ReviewPlace::Line(ReviewLine::new(path, side, line))
}

/// A thread: its id, where it is, how tall what it says is.
type Thread = (&'static str, ReviewPlace, f32);

/// The replies of a thread under its first comment.
#[derive(Clone, Default)]
struct Replies {
    /// The thread's id.
    thread: &'static str,
    /// How tall what each says is.
    heights: Vec<f32>,
    /// The reply pointed at, if one is.
    pointed: Option<usize>,
    folded: bool,
}

struct Pane {
    state: Entity<ReviewDiffState>,
    threads: Vec<Thread>,
    replies: Replies,
    highlight: Highlight,
    split: bool,
    wrap: bool,
    height: f32,
    /// How many times it was drawn.
    drawn: usize,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.drawn += 1;
        let mut diff = ReviewDiff::new("diff", &self.state, diff_labels())
            .split(self.split)
            .wrap_lines(self.wrap)
            .on_viewed(|_, _, _, _| {})
            .on_comment_file(|_, _, _| {});
        for (id, at, height) in self.threads.clone() {
            let replies = Some(self.replies.clone())
                .filter(|replies| replies.thread == id)
                .unwrap_or_default();
            let highlight = self.highlight.clone();
            let thread = move |_: &mut Window, _: &mut gpui_kit::App| {
                let first = ReviewThread::new(id, "Thread", thread_labels())
                    .collapsed(replies.folded)
                    .comment(Comment::new((ElementId::from(id), "comment"), "Ada").body(div().h(px(height))));
                replies.heights.iter().enumerate().fold(first, |thread, (at, height)| {
                    let reply = Comment::new(REPLIES[at], "Grace").body(div().h(px(*height)));
                    thread.comment(if replies.pointed == Some(at) {
                        reply.highlighted(&highlight, "The comment the link leads to")
                    } else {
                        reply
                    })
                })
            };
            diff = match at {
                ReviewPlace::Line(at) => diff.thread(at, thread),
                ReviewPlace::File(path) => diff.file_thread(path, thread),
            };
        }
        div().size_full().child(div().h(px(self.height)).child(diff))
    }
}

fn diff_labels() -> ReviewDiffLabels {
    ReviewDiffLabels {
        changes: "Changes".into(),
        viewed: "Viewed".into(),
        viewed_file: Rc::new(|path| format!("Viewed {path}").into()),
        comment_file: Rc::new(|path| format!("Comment on {path}").into()),
        comment_file_tooltip: "Comment on this file".into(),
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
        folded: Rc::new(|label, _| label.to_owned().into()),
    }
}

/// The pane, `before` told its change before the first frame.
fn pane_asked(
    cx: &mut TestAppContext,
    threads: Vec<Thread>,
    split: bool,
    before: impl FnOnce(&mut ReviewDiffState, &mut Window, &mut Context<ReviewDiffState>),
) -> (Entity<Pane>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
        // The scrollbar's fade asks for frames, which would hide one missing here.
        cx.set_reduce_motion(true);
    });
    let (pane, cx) = cx.add_window_view(|window, cx| Pane {
        state: cx.new(|cx| {
            let mut state = ReviewDiffState::new(files(), cx);
            before(&mut state, window, cx);
            state
        }),
        threads,
        replies: Replies::default(),
        highlight: Highlight::new(),
        split,
        wrap: false,
        height: HEIGHT,
        drawn: 0,
    });
    settle(cx);
    (pane, cx)
}

fn pane(cx: &mut TestAppContext, threads: Vec<Thread>, split: bool) -> (Entity<Pane>, &mut VisualTestContext) {
    pane_asked(cx, threads, split, |_, _, _| {})
}

/// Draws the frames the window asks for, and no other.
fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    for _ in 0..FRAMES {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
}

/// More frames than anything here takes to be in place.
const FRAMES: usize = 6;

fn change(pane: &Entity<Pane>, cx: &mut VisualTestContext, change: impl FnOnce(&mut Pane)) {
    cx.update(|_, cx| {
        pane.update(cx, |pane, cx| {
            change(pane);
            cx.notify();
        });
    });
    settle(cx);
}

fn with_state<R>(
    pane: &Entity<Pane>,
    cx: &mut VisualTestContext,
    update: impl FnOnce(&mut ReviewDiffState, &mut Window, &mut Context<ReviewDiffState>) -> R,
) -> R {
    let result = cx.update(|window, cx| {
        let state = pane.read(cx).state.clone();
        state.update(cx, |state, cx| update(state, window, cx))
    });
    settle(cx);
    result
}

fn scroll_to(pane: &Entity<Pane>, cx: &mut VisualTestContext, id: &'static str, at: &ReviewPlace) -> bool {
    with_state(pane, cx, |state, window, cx| state.scroll_to_thread(id, at, window, cx))
}

/// Where the thread `id` is in the pane, from its top, when it is drawn.
fn place(cx: &mut VisualTestContext, id: &'static str) -> Option<(f32, f32)> {
    cx.update(|window, _| {
        let pane: Bounds<Pixels> = window.find("diff").bounds();
        window.try_find(id).map(|thread| {
            let bounds = thread.bounds();
            (
                f32::from(bounds.top() - pane.top()),
                f32::from(bounds.bottom() - pane.top()),
            )
        })
    })
}

/// The thread `id` is whole in the pane, clear of the file's header and, over that, of `over`.
#[track_caller]
fn assert_whole_under(cx: &mut VisualTestContext, id: &'static str, over: f32) {
    let (top, bottom) = place(cx, id).unwrap_or_else(|| panic!("{id} is not drawn"));
    assert!(top >= HEADER + over, "{id} is under the header: {top}");
    assert!(bottom <= HEIGHT, "{id} is cut: {bottom}");
}

/// The thread `id` is whole in the pane, with the line it is on.
#[track_caller]
fn assert_whole(cx: &mut VisualTestContext, id: &'static str) {
    assert_whole_under(cx, id, LINE + AROUND);
}

/// The thread `id`, taller than the pane, is there from its first line, near the top.
#[track_caller]
fn assert_first_line(cx: &mut VisualTestContext, id: &'static str) {
    let (top, bottom) = place(cx, id).unwrap_or_else(|| panic!("{id} is not drawn"));
    assert!((30. ..=100.).contains(&top), "{id} starts at {top}");
    assert!(bottom > HEIGHT, "{id} is short");
}

/// Nothing asks for another frame any more.
#[track_caller]
fn assert_rests(pane: &Entity<Pane>, cx: &mut VisualTestContext, what: &str) {
    settle(cx);
    // The scrollbar hides again.
    cx.executor().advance_clock(Duration::from_secs(5));
    settle(cx);
    let drawn = |cx: &mut VisualTestContext| cx.read(|cx| pane.read(cx).drawn);
    let before = drawn(cx);
    settle(cx);
    assert_eq!(drawn(cx), before, "{what}: still drawing");
}

/// The comment `id` is in the pane from its first line, clear of the file's header, and whole.
#[track_caller]
fn assert_comment(cx: &mut VisualTestContext, id: &'static str, what: &str) {
    let (top, bottom) = place(cx, id).unwrap_or_else(|| panic!("{what}: {id} is not drawn"));
    assert!(top >= HEADER, "{what}: {id} is under the header: {top}");
    assert!(bottom <= HEIGHT, "{what}: {id} is cut: {bottom}");
}

fn has_focus(pane: &Entity<Pane>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let state = pane.read(cx).state.clone();
        state.read(cx).focus_handle(cx).is_focused(window)
    })
}

fn wheel(cx: &mut VisualTestContext, by: f32) {
    cx.update(|window, cx| {
        window.scroll("diff", ScrollDelta::Pixels(point(px(0.), px(-by))), cx);
    });
    settle(cx);
}

#[gpui_kit::test]
fn a_thread_comes_into_view_on_either_side_in_both_views(cx: &mut TestAppContext) {
    let at = [
        ("old", line(MAIN, Side::Old, 250)),
        ("new", line(MAIN, Side::New, 220)),
        // Unchanged, near a change: on both sides.
        ("same-old", line(LIB, Side::Old, 221)),
        ("same-new", line(LIB, Side::New, 249)),
        ("last", line(MAIN, Side::New, 300)),
        // Folded with the lines around it.
        ("folded-old", line(LIB, Side::Old, 150)),
        ("folded-new", line(MAIN, Side::New, 151)),
    ];
    for split in [false, true] {
        let threads = at.iter().map(|(id, at)| (*id, at.clone(), 100.)).collect();
        let (pane, cx) = pane(cx, threads, split);
        assert!(!has_focus(&pane, cx));
        for (id, at) in &at {
            assert!(scroll_to(&pane, cx, id, at), "{id}, side by side: {split}");
            assert_whole(cx, id);
            assert!(has_focus(&pane, cx));
        }
    }
}

#[gpui_kit::test]
fn its_file_is_unfolded(cx: &mut TestAppContext) {
    let (at, file) = (line(MAIN, Side::New, 220), ReviewPlace::File(MAIN.into()));
    let (pane, cx) = pane(
        cx,
        vec![("line", at.clone(), 100.), ("file", file.clone(), 100.)],
        false,
    );
    with_state(&pane, cx, |state, _, cx| state.fold_viewed([LIB, MAIN], cx));
    assert!(scroll_to(&pane, cx, "line", &at));
    assert_whole(cx, "line");
    with_state(&pane, cx, |state, _, cx| state.set_folded(MAIN, true, cx));
    assert!(scroll_to(&pane, cx, "file", &file));
    assert_whole_under(cx, "file", 0.);
    // The lines under it are there again: they fill the pane, so the file's header is at its top.
    assert!(place(cx, "file").is_some_and(|(top, _)| top < 100.));
}

#[gpui_kit::test]
fn a_thread_on_a_whole_file_comes_under_its_header(cx: &mut TestAppContext) {
    let (logo, main) = (ReviewPlace::File(LOGO.into()), ReviewPlace::File(MAIN.into()));
    let threads = vec![
        ("logo", logo.clone(), 100.),
        ("long", main.clone(), 1000.),
        ("second", main.clone(), 100.),
    ];
    let (pane, cx) = pane(cx, threads, false);
    assert!(
        scroll_to(&pane, cx, "logo", &logo),
        "a file without its lines has threads"
    );
    assert_whole_under(cx, "logo", 0.);
    assert!(scroll_to(&pane, cx, "long", &main));
    assert_first_line(cx, "long");
    assert!(scroll_to(&pane, cx, "second", &main), "under a long one");
    assert_whole_under(cx, "second", 0.);
}

#[gpui_kit::test]
fn a_long_thread_shows_from_its_first_line(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let threads = vec![
        ("long", at.clone(), 1000.),
        ("longer", at.clone(), 1500.),
        ("short", at.clone(), 50.),
    ];
    for split in [false, true] {
        let (pane, cx) = pane(cx, threads.clone(), split);
        for id in ["long", "longer"] {
            assert!(scroll_to(&pane, cx, id, &at));
            assert_first_line(cx, id);
        }
        assert!(scroll_to(&pane, cx, "short", &at));
        assert_whole(cx, "short");
        assert!(scroll_to(&pane, cx, "long", &at), "back up");
        assert_first_line(cx, "long");
    }
}

#[gpui_kit::test]
fn a_thread_under_a_line_after_a_long_thread_comes_into_view(cx: &mut TestAppContext) {
    // The rows over it were never drawn: their height isn't known when it is asked for.
    let at = line(LIB, Side::New, 251);
    let threads = vec![("long", line(LIB, Side::New, 250), 1500.), ("next", at.clone(), 100.)];
    for split in [false, true] {
        let (pane, cx) = pane(cx, threads.clone(), split);
        assert!(scroll_to(&pane, cx, "next", &at));
        assert_whole(cx, "next");
    }
}

#[gpui_kit::test]
fn a_thread_under_a_line_after_several_long_threads_comes_into_view(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 249);
    let threads = vec![
        ("long-0", line(LIB, Side::New, 246), 1500.),
        ("long-1", line(LIB, Side::New, 247), 900.),
        ("long-2", line(LIB, Side::New, 248), 1500.),
        ("next", at.clone(), 100.),
    ];
    for split in [false, true] {
        let (pane, cx) = pane(cx, threads.clone(), split);
        assert!(scroll_to(&pane, cx, "next", &at));
        assert_whole(cx, "next");
        assert_rests(&pane, cx, "after long threads");
    }
}

#[gpui_kit::test]
fn wrapped_lines_change_nothing(cx: &mut TestAppContext) {
    let at = line(MAIN, Side::Old, 250);
    let (pane, cx) = pane(cx, vec![("thread", at.clone(), 100.)], true);
    change(&pane, cx, |pane| pane.wrap = true);
    assert!(scroll_to(&pane, cx, "thread", &at));
    assert_whole(cx, "thread");
}

#[gpui_kit::test]
fn without_its_place_nothing_moves_and_it_says_so(cx: &mut TestAppContext) {
    let (pane, cx) = pane(cx, vec![("first", line(LIB, Side::New, 1), 100.)], false);
    let before = place(cx, "first");
    for at in [
        line(LIB, Side::New, 301),
        line(LOGO, Side::New, 1),
        line("src/gone.rs", Side::New, 1),
        ReviewPlace::File("src/gone.rs".into()),
    ] {
        assert!(!scroll_to(&pane, cx, "none", &at), "{at:?}");
        assert_eq!(place(cx, "first"), before, "{at:?}");
        assert!(!has_focus(&pane, cx), "{at:?}");
    }
}

#[gpui_kit::test]
fn asked_for_before_the_first_layout_it_is_in_view(cx: &mut TestAppContext) {
    let at = line(MAIN, Side::Old, 250);
    for split in [false, true] {
        let ask = at.clone();
        let (pane, cx) = pane_asked(
            cx,
            vec![("thread", at.clone(), 100.)],
            split,
            move |state, window, cx| {
                state.fold_viewed([MAIN], cx);
                assert!(state.scroll_to_thread("thread", &ask, window, cx));
            },
        );
        assert_whole(cx, "thread");
        assert!(has_focus(&pane, cx));
    }
}

#[gpui_kit::test]
fn asked_for_as_the_files_are_read_again_it_is_in_view(cx: &mut TestAppContext) {
    let at = line(MAIN, Side::New, 220);
    let (pane, cx) = pane(cx, vec![("thread", at.clone(), 100.)], false);
    let found = with_state(&pane, cx, |state, window, cx| {
        state.set_files(files(), cx);
        state.scroll_to_thread("thread", &at, window, cx)
    });
    assert!(found);
    assert_whole(cx, "thread");
    // Read again after it was asked for: still what the user wants to see.
    with_state(&pane, cx, |state, _, cx| state.set_files(files(), cx));
    assert_whole(cx, "thread");
    // Its file gone from the change: the change shows from its top, and it is asked for no more.
    with_state(&pane, cx, |state, _, cx| state.set_files([long_file(LIB)], cx));
    assert_eq!(place(cx, "thread"), None);
    with_state(&pane, cx, |state, _, cx| state.set_files(files(), cx));
    assert_eq!(place(cx, "thread"), None);
}

#[gpui_kit::test]
fn a_thread_that_comes_later_is_brought_as_it_comes(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let (pane, cx) = pane(cx, vec![], false);
    assert!(scroll_to(&pane, cx, "thread", &at), "its line is there");
    assert_rests(&pane, cx, "waiting for it");
    change(&pane, cx, |pane| {
        pane.threads = vec![("long", at.clone(), 1000.), ("thread", at.clone(), 100.)];
    });
    assert_whole(cx, "thread");
    // It loads, and what is over it too.
    change(&pane, cx, |pane| {
        pane.threads[0].2 = 1300.;
        pane.threads[1].2 = 200.;
    });
    assert_whole(cx, "thread");
}

/// Something the user does in the change.
type TakeOver = fn(&mut VisualTestContext);

#[gpui_kit::test]
fn the_user_is_never_fought(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let threads = vec![("long", at.clone(), 600.), ("thread", at.clone(), 100.)];
    let (pane, cx) = pane(cx, threads, false);
    let ways: [(&str, TakeOver); 3] = [
        ("wheel", |cx| wheel(cx, -30.)),
        ("press", |cx| cx.update(|window, cx| window.click("thread", cx))),
        ("key", |cx| gargouille_ui::test_support::press(cx, "up")),
    ];
    for (way, take_over) in ways {
        change(&pane, cx, |pane| pane.threads[0].2 = 600.);
        assert!(scroll_to(&pane, cx, "thread", &at));
        assert_whole(cx, "thread");
        take_over(cx);
        settle(cx);
        let read = place(cx, "thread").expect("still in sight");
        change(&pane, cx, |pane| pane.threads[0].2 = 700.);
        let after = place(cx, "thread").map(|(top, _)| top);
        assert!(
            after.is_none_or(|top| (top - read.0 - 100.).abs() < 1.),
            "{way}: what loads over it pushes it, {read:?} then {after:?}"
        );
    }
}

#[gpui_kit::test]
fn a_file_asked_for_after_it_takes_its_place(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let (pane, cx) = pane(cx, vec![("thread", at.clone(), 100.)], false);
    assert!(scroll_to(&pane, cx, "thread", &at));
    with_state(&pane, cx, |state, window, cx| {
        assert!(state.scroll_to_file(MAIN, window, cx));
    });
    assert_eq!(place(cx, "thread"), None);
    with_state(&pane, cx, |state, _, cx| state.set_files(files(), cx));
    assert_eq!(place(cx, "thread"), None, "the thread is no longer asked for");
}

#[gpui_kit::test]
fn at_rest_it_draws_nothing(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let (pane, cx) = pane(
        cx,
        vec![("thread", at.clone(), 100.), ("long", at.clone(), 900.)],
        false,
    );
    // Asked for at a place that has threads, but not this one, too.
    for id in ["thread", "long", "never"] {
        assert!(scroll_to(&pane, cx, id, &at));
        assert_rests(&pane, cx, id);
    }
}

#[gpui_kit::test]
fn a_pane_too_low_for_a_thread_rests_too(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 251);
    let (pane, cx) = pane(
        cx,
        vec![("long", line(LIB, Side::New, 250), 900.), ("thread", at.clone(), 100.)],
        false,
    );
    for height in [0., 10., 50., 90.] {
        change(&pane, cx, |pane| pane.height = height);
        assert!(scroll_to(&pane, cx, "thread", &at));
        assert_rests(&pane, cx, &format!("{height} high"));
    }
    // Given room again, the thread is there: it is still asked for.
    change(&pane, cx, |pane| pane.height = HEIGHT);
    assert_whole(cx, "thread");
}

/// A line of code can fill a low pane alone, once wrapped: its thread, in the same row, is still
/// brought into view, and it ends there.
#[gpui_kit::test]
fn under_a_wrapped_line_taller_than_the_pane_a_thread_comes_into_view_and_rests(cx: &mut TestAppContext) {
    let long = |name: &str| format!("let {name} = \"{}\";", "word ".repeat(600));
    // The lines over it wrap as much: none is as tall as counted.
    let hunk = format!(
        "@@ -1,4 +1,4 @@\n {}\n {}\n-let c = 2;\n+{}\n let d = 3;\n",
        long("a"),
        long("b"),
        long("c")
    );
    for (split, side) in [(false, Side::New), (true, Side::New), (true, Side::Old)] {
        let at = line(LIB, side, 3);
        let (pane, cx) = pane(cx, vec![("thread", at.clone(), 10.)], split);
        let read_again = |cx: &mut VisualTestContext| {
            let mut files = files();
            files[0] = ReviewFile::new(LIB, FileStatus::Modified, hunk.clone());
            with_state(&pane, cx, |state, _, cx| state.set_files(files, cx));
        };
        change(&pane, cx, |pane| pane.wrap = true);
        for height in (60..=200).step_by(10) {
            let what = format!("{height} high, side by side: {split}, {side:?}");
            change(&pane, cx, |pane| pane.height = f32::from(u8::try_from(height).unwrap()));
            // Read again: no line is measured yet.
            read_again(cx);
            assert!(scroll_to(&pane, cx, "thread", &at), "{what}");
            assert_rests(&pane, cx, &what);
            if height > 90 {
                let (top, _) = place(cx, "thread").unwrap_or_else(|| panic!("{what}: not drawn"));
                assert!(
                    (HEADER..f32::from(u8::try_from(height).unwrap())).contains(&top),
                    "{what}: {top}"
                );
            }
        }
    }
}

#[gpui_kit::test]
fn a_comment_far_down_a_long_thread_is_in_view(cx: &mut TestAppContext) {
    let (on_line, on_file) = (line(LIB, Side::New, 250), ReviewPlace::File(MAIN.into()));
    for (at, split) in [(&on_line, false), (&on_line, true), (&on_file, false), (&on_file, true)] {
        let (pane, cx) = pane(cx, vec![("thread", at.clone(), 900.)], split);
        for (reply, heights) in [
            // Followed by more than the pane holds, by a little, by nothing.
            (0, [100., 900., 100.]),
            (1, [900., 100., 100.]),
            (2, [900., 100., 100.]),
        ] {
            let what = format!("{at:?}, side by side: {split}, reply {reply}");
            change(&pane, cx, |pane| {
                pane.replies = Replies {
                    thread: "thread",
                    heights: heights.to_vec(),
                    pointed: Some(reply),
                    folded: false,
                };
            });
            assert!(scroll_to(&pane, cx, "thread", at), "{what}");
            assert_comment(cx, REPLIES[reply], &what);
            assert_rests(&pane, cx, &what);
        }
        // Taller than the pane itself: from its first line, right under the header.
        change(&pane, cx, |pane| {
            pane.replies.heights = vec![900., 900., 900.];
            pane.replies.pointed = Some(1);
        });
        assert!(scroll_to(&pane, cx, "thread", at));
        let (top, bottom) = place(cx, REPLIES[1]).expect("drawn");
        assert!((HEADER..HEADER + AROUND).contains(&top), "{top}");
        assert!(bottom > HEIGHT);
        assert_rests(&pane, cx, "a tall comment");
    }
}

#[gpui_kit::test]
fn a_comment_at_the_start_of_a_long_thread_leaves_its_line_in_view(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let (pane, cx) = pane(cx, vec![("thread", at.clone(), 50.)], false);
    change(&pane, cx, |pane| {
        pane.replies = Replies {
            thread: "thread",
            heights: vec![50., 900.],
            pointed: Some(0),
            folded: false,
        };
    });
    assert!(scroll_to(&pane, cx, "thread", &at));
    assert_first_line(cx, "thread");
    assert!(place(cx, "thread").is_some_and(|(top, _)| top >= HEADER + LINE));
    assert_comment(cx, REPLIES[0], "near the start");
}

#[gpui_kit::test]
fn a_thread_that_fits_is_whole_whichever_comment_is_pointed_at(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    for split in [false, true] {
        let (pane, cx) = pane(cx, vec![("thread", at.clone(), 15.)], split);
        for (reply, id) in REPLIES.into_iter().enumerate() {
            change(&pane, cx, |pane| {
                pane.replies = Replies {
                    thread: "thread",
                    heights: vec![15.; 3],
                    pointed: Some(reply),
                    folded: false,
                };
            });
            assert!(scroll_to(&pane, cx, "thread", &at));
            assert_whole(cx, "thread");
            assert_comment(cx, id, "in a thread that fits");
        }
    }
}

#[gpui_kit::test]
fn a_folded_thread_shows_its_line_and_its_comment_once_open(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let (pane, cx) = pane(cx, vec![("thread", at.clone(), 900.)], false);
    change(&pane, cx, |pane| {
        pane.replies = Replies {
            thread: "thread",
            heights: vec![900., 100.],
            pointed: Some(1),
            folded: true,
        };
    });
    assert!(scroll_to(&pane, cx, "thread", &at));
    assert_whole(cx, "thread");
    assert!(place(cx, "thread").is_some_and(|(top, bottom)| bottom - top < 3. * LINE));
    assert_eq!(place(cx, REPLIES[1]), None);
    // Opened by its owner, not by the user in the change: the comment is still asked for.
    change(&pane, cx, |pane| pane.replies.folded = false);
    assert_comment(cx, REPLIES[1], "opened");
}

#[gpui_kit::test]
fn a_comment_that_comes_with_the_files_read_again_is_in_view(cx: &mut TestAppContext) {
    let at = line(MAIN, Side::New, 220);
    for split in [false, true] {
        let (pane, cx) = pane(cx, vec![("thread", at.clone(), 900.)], split);
        assert!(scroll_to(&pane, cx, "thread", &at));
        assert_first_line(cx, "thread");
        cx.update(|_, cx| {
            pane.update(cx, |pane, cx| {
                pane.replies = Replies {
                    thread: "thread",
                    heights: vec![900., 100.],
                    pointed: Some(1),
                    folded: false,
                };
                pane.state.update(cx, |state, cx| state.set_files(files(), cx));
                cx.notify();
            });
        });
        settle(cx);
        assert_comment(cx, REPLIES[1], "read again");
        // And again, with nothing new.
        with_state(&pane, cx, |state, _, cx| state.set_files(files(), cx));
        assert_comment(cx, REPLIES[1], "read twice");
        assert_rests(&pane, cx, "read twice");
    }
}

#[gpui_kit::test]
fn a_file_folded_with_its_thread_in_view_stays_folded(cx: &mut TestAppContext) {
    let at = line(LIB, Side::New, 250);
    let (pane, cx) = pane(cx, vec![("thread", at.clone(), 100.)], false);
    assert!(scroll_to(&pane, cx, "thread", &at));
    assert_whole(cx, "thread");
    with_state(&pane, cx, |state, _, cx| state.set_folded(LIB, true, cx));
    assert_eq!(place(cx, "thread"), None);
    assert_rests(&pane, cx, "folded");
}
