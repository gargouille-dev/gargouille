//! A change under review, alone: its diff with threads under their lines or their file's
//! header, threads open and folded, their reactions, and the review's "⋯" menu. Real public
//! data: tokio-rs/tokio#8870 (its diff, its one thread), tokio-rs/tokio#8755 (a comment on a
//! whole file, a resolved thread) and tokio-rs/tokio#8757 (reactions, as one of those who gave
//! them sees them). The reactions offered are the sample sources' (GitHub's eight, GitLab's).

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use std::rc::Rc;

use gargouille_model::{FileStatus, Side};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, Entity, SharedString, Window, div, rems, size};

use super::Story;
use super::tokio_8870::{HARNESS, LOCAL, MOD, TEST};
use crate::samples;
use crate::tokens::Space;
use crate::{
    Comment, FinishReview, Markdown, PendingComment, Reaction, ReactionCount, Reactions, ReactionsLabels, RelativeTime,
    ReviewDiff, ReviewDiffLabels, ReviewDiffState, ReviewFile, ReviewLine, ReviewLines, ReviewOptions,
    ReviewOptionsLabels, ReviewThread, ReviewThreadLabels, TextareaState, ThreadVisibility,
};

pub(super) const PATCH: &str = include_str!("data/tokio-8870.patch");
const PATCH_8755: &str = include_str!("data/tokio-8755.patch");
/// podman-desktop/podman-desktop#20288, "parse env files with Windows line endings": TypeScript.
const PATCH_PD_20288: &str = include_str!("data/podman-desktop-20288.patch");
const SLEEP: &str = "tokio/src/time/sleep.rs";
const TIME_ALT: &str = "tokio/tests/time_alt.rs";

/// The review menu's words, in English, as the app's locale file has them.
pub(super) fn review_options_labels() -> ReviewOptionsLabels {
    ReviewOptionsLabels {
        button: "Review options".into(),
        threads: "Threads".into(),
        show_all: "Show all".into(),
        hide_all: "Hide all".into(),
        hide_resolved: "Hide resolved".into(),
    }
}

/// The reactions' words, in English: a reaction's name is its source's.
pub(super) fn reactions_labels() -> ReactionsLabels {
    ReactionsLabels {
        reactions: "Reactions".into(),
        add: "Add a reaction".into(),
        name: Rc::new(|reaction| reaction.name.into()),
        given: Rc::new(|name, count, mine| {
            if mine {
                format!("{name}, {count}, yours").into()
            } else {
                format!("{name}, {count}").into()
            }
        }),
    }
}

/// A review thread's words, in English, as the app's locale file has them.
pub(super) fn review_thread_labels() -> ReviewThreadLabels {
    ReviewThreadLabels {
        pending: "Pending".into(),
        resolved: "Resolved".into(),
        reply: "Reply".into(),
        resolve: "Resolve".into(),
        unresolve: "Unresolve".into(),
        edit: "Edit".into(),
        delete: "Delete".into(),
        comments: Rc::new(|count| match count {
            1 => "1 comment".into(),
            count => format!("{count} comments").into(),
        }),
        replies: Rc::new(|count| match count {
            1 => "1 reply".into(),
            count => format!("{count} replies").into(),
        }),
        more_replies: Rc::new(|count| match count {
            1 => "1 more reply".into(),
            count => format!("{count} more replies").into(),
        }),
        folded: Rc::new(|label, replies| match replies {
            1 => format!("{label}, folded: 1 reply").into(),
            replies => format!("{label}, folded: {replies} replies").into(),
        }),
    }
}

/// A change's words, in English, as the app's locale file has them.
pub(super) fn review_diff_labels() -> ReviewDiffLabels {
    ReviewDiffLabels {
        changes: "Changes".into(),
        viewed: "Viewed".into(),
        viewed_file: Rc::new(|path| format!("Viewed {path}").into()),
        comment_file: Rc::new(|path| format!("Comment on {path}").into()),
        comment_file_tooltip: "Comment on this file".into(),
    }
}

pub(super) fn stories() -> Vec<Story> {
    [diff_stories(), thread_stories()].concat()
}

/// A story of `component`, `width` by `height` rems.
fn story(
    component: &'static str,
    name: &'static str,
    width: f32,
    height: f32,
    render: fn(&mut Window, &mut App) -> AnyElement,
) -> Story {
    Story {
        component,
        name,
        size: size(rems(width), rems(height)),
        render,
    }
}

/// The whole change, in its states.
fn diff_stories() -> Vec<Story> {
    vec![
        story("ReviewDiff", "review-diff", 90., 44., |window, cx| {
            review_diff("rd-split", true, window, cx)
        }),
        story("ReviewDiff", "review-diff-unified", 60., 44., |window, cx| {
            review_diff("rd-unified", false, window, cx)
        }),
        story("ReviewDiff", "review-file-comment", 60., 56., review_file_comment),
        story(
            "ReviewDiff",
            "review-diff-file-opened",
            60.,
            24.,
            review_diff_file_opened,
        ),
        story("ReviewDiff", "review-diff-thread-pointed", 60., 36., |window, cx| {
            review_diff_thread_pointed("rd-pointed", false, window, cx)
        }),
        story(
            "ReviewDiff",
            "review-diff-split-thread-pointed",
            90.,
            36.,
            |window, cx| review_diff_thread_pointed("rd-split-pointed", true, window, cx),
        ),
        // The thread is taller than the pane: from its second comment, the one pointed at.
        story("ReviewDiff", "review-diff-comment-pointed", 60., 16., |window, cx| {
            review_diff_thread_pointed("rd-comment-pointed", false, window, cx)
        }),
        story(
            "ReviewDiff",
            "review-diff-highlighted",
            60.,
            44.,
            review_diff_highlighted,
        ),
        // Files known by their name, not their extension: a lock file and a shell start-up file.
        story(
            "ReviewDiff",
            "review-diff-highlighted-by-name",
            60.,
            24.,
            review_diff_highlighted_by_name,
        ),
        story(
            "ReviewDiff",
            "review-diff-c-cpp-builds",
            60.,
            40.,
            review_diff_c_cpp_builds,
        ),
        story("ReviewDiff", "review-diff-html-css", 60., 20., review_diff_html_css),
        story("ReviewDiff", "review-diff-not-shown", 60., 18., review_diff_not_shown),
        // A narrow pane: long lines cut, then wrapped, in one column and side by side.
        story("ReviewDiff", "review-diff-long-lines-cut", 32., 24., |window, cx| {
            review_diff_long_lines("rd-cut", false, false, window, cx)
        }),
        story(
            "ReviewDiff",
            "review-diff-long-lines-wrapped",
            32.,
            24.,
            |window, cx| review_diff_long_lines("rd-wrapped", false, true, window, cx),
        ),
        story(
            "ReviewDiff",
            "review-diff-split-long-lines-cut",
            64.,
            24.,
            |window, cx| review_diff_long_lines("rd-split-cut", true, false, window, cx),
        ),
        story(
            "ReviewDiff",
            "review-diff-split-long-lines-wrapped",
            64.,
            24.,
            |window, cx| review_diff_long_lines("rd-split-wrapped", true, true, window, cx),
        ),
    ]
}

/// What is in the change: its threads, their reactions, the menu showing or hiding them.
fn thread_stories() -> Vec<Story> {
    vec![
        story("ReviewThread", "review-thread", 44., 44., review_threads),
        story(
            "ReviewThread",
            "review-thread-long-author",
            24.,
            5.,
            review_thread_long_author,
        ),
        story(
            "ReviewThread",
            "review-thread-collapsed",
            44.,
            14.,
            review_threads_collapsed,
        ),
        story(
            "ReviewThread",
            "review-thread-highlighted",
            44.,
            67.,
            review_threads_highlighted,
        ),
        story("Reactions", "review-reactions", 44., 30., review_reactions),
        story(
            "Reactions",
            "review-reactions-gitlab",
            36.,
            14.,
            review_reactions_gitlab,
        ),
        story("ReviewOptions", "review-threads-menu", 40., 16., review_threads_menu),
    ]
}

/// GitHub's reaction `key`.
fn github(key: &str) -> Reaction {
    samples::GITHUB_REACTIONS
        .iter()
        .copied()
        .find(|reaction| reaction.key == key)
        .expect("one of GitHub's reactions")
}

/// A part of `id`.
fn part(id: &'static str, part: &'static str) -> ElementId {
    (ElementId::from(id), part).into()
}

/// The one thread of tokio-rs/tokio#8870, on `local.rs` line 1113: two of its five comments
/// shown. It has no reaction: only the button to add one.
pub(super) fn tokio_thread(id: &'static str) -> ReviewThread {
    tokio_thread_pointed(id, None)
}

/// That thread, its second comment maybe the one a link led to.
fn tokio_thread_pointed(id: &'static str, highlight: Option<&crate::Highlight>) -> ReviewThread {
    let answer = Comment::new(part(id, "darksonn"), "Darksonn")
        .role("Author")
        .time(RelativeTime::new(part(id, "t2"), "6d", "3 December 2026, 15:49"))
        .body(Markdown::new(
            part(id, "b2"),
            "I'm not sure how that would help.\n\nWe called wake on the waker as we needed to. That \
             it's broken is the person who wants the wakeup's problem.",
        ));
    ReviewThread::new(id, "Thread on local.rs line 1113", review_thread_labels())
        .comment(
            Comment::new(part(id, "add-sp"), "ADD-SP")
                .role("Member")
                .time(RelativeTime::new(part(id, "t1"), "6d", "3 December 2026, 13:05"))
                .body(Markdown::new(
                    part(id, "b1"),
                    "Since this change discards the panic, this future will hang forever silently until a \
                     manually poll.\n\nShall we re-throw this panic after the `drop_reference()`?",
                )),
        )
        .comment(match highlight {
            Some(highlight) => answer.highlighted(highlight, "The comment the link leads to"),
            None => answer,
        })
        .excerpt("Since this change discards the panic, this future will hang forever silently until a manually poll.")
        .hidden_replies(3, |_, _| {})
        .reactions(samples::GITHUB.reactions, reactions_labels())
        .on_react(|_, _, _, _| {})
        .on_toggle(|_, _, _| {})
        .on_reply(|_, _| {})
        .on_resolve(|_, _| {})
}

/// Your comment on `harness.rs` line 87, not sent yet.
pub(super) fn tokio_pending(id: &'static str) -> ReviewThread {
    ReviewThread::pending(
        id,
        "Your pending comment on harness.rs line 87",
        Comment::new(part(id, "you"), "You").body(Markdown::new(
            part(id, "body"),
            "Could `DropRef` live beside `RawTask`, so that `wake_by_ref` can use the same guard?",
        )),
        review_thread_labels(),
    )
    .excerpt("Could DropRef live beside RawTask, so that wake_by_ref can use the same guard?")
    .on_toggle(|_, _, _| {})
    .on_edit(|_, _| {})
    .on_delete(|_, _| {})
}

/// The files of a pull request's patch, each with its own, as a forge gives them.
pub(super) fn files(patch: &str) -> Vec<ReviewFile> {
    patch
        .split_inclusive('\n')
        .fold(Vec::<String>::new(), |mut files, line| {
            match files.last_mut() {
                Some(file) if !line.starts_with("diff --git") => file.push_str(line),
                _ => files.push(line.to_owned()),
            }
            files
        })
        .into_iter()
        .map(|file| {
            let name = file
                .lines()
                .next()
                .and_then(|head| head.rsplit_once(" b/"))
                .map_or_else(String::new, |(_, name)| name.to_owned());
            ReviewFile::new(name, FileStatus::Modified, file)
        })
        .collect()
}

/// The diff's state: the pull request's four files, parsed once, the viewed one folded.
pub(super) fn tokio_diff(key: &'static str, window: &mut Window, cx: &mut App) -> Entity<ReviewDiffState> {
    window.use_keyed_state(key, cx, move |_, cx| {
        let mut state = ReviewDiffState::new(files(PATCH), cx);
        state.fold_viewed([MOD], cx);
        state
    })
}

/// The pull request's change: a thread and your pending comment under their lines, `mod.rs`
/// viewed (folded), a button to comment on each file, and in one column the "+" at the end of
/// lines selected.
pub(super) fn tokio_review_diff(id: &'static str, state: &Entity<ReviewDiffState>, split: bool) -> ReviewDiff {
    ReviewDiff::new(id, state, review_diff_labels())
        .split(split)
        .thread(ReviewLine::new(HARNESS, Side::New, 87), |_, _| {
            tokio_pending("pending-87")
        })
        .thread(ReviewLine::new(LOCAL, Side::New, 1113), |_, _| {
            tokio_thread("thread-1113")
        })
        .viewed([SharedString::from(MOD)])
        .on_viewed(|_, _, _, _| {})
        .on_comment(|_, _, _| {})
        .on_comment_file(|_, _, _| {})
}

fn review_diff(key: &'static str, split: bool, window: &mut Window, cx: &mut App) -> AnyElement {
    let state = tokio_diff(key, window, cx);
    if !split {
        // Lines selected: the "+" at their end comments on them.
        let selected = window.use_keyed_state((ElementId::from(key), "selected"), cx, |_, _| false);
        if !*selected.read(cx) {
            selected.update(cx, |selected, _| *selected = true);
            state.update(cx, |state, cx| {
                state.select_lines(Some(ReviewLines::new(HARNESS, Side::New, 81, 83)), cx);
            });
        }
    }
    div()
        .size_full()
        .child(tokio_review_diff(key, &state, split))
        .into_any_element()
}

/// The pull request's change, its last file opened from the file tree: its header at the top,
/// the change focused.
fn review_diff_file_opened(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("rd-opened", cx, |window, cx| {
        let mut state = ReviewDiffState::new(files(PATCH), cx);
        state.fold_viewed([MOD], cx);
        state.scroll_to_file(TEST, window, cx);
        state
    });
    div()
        .size_full()
        .child(tokio_review_diff("rd-opened", &state, false))
        .into_any_element()
}

/// The pull request's change, brought to the thread on `local.rs` before it was first drawn: under
/// its file's header, with its line where the pane has room for it all, the comment a link led to
/// highlighted, the change focused.
fn review_diff_thread_pointed(key: &'static str, split: bool, window: &mut Window, cx: &mut App) -> AnyElement {
    let at = ReviewLine::new(LOCAL, Side::New, 1113);
    let place = crate::ReviewPlace::Line(at.clone());
    let shown = window.use_keyed_state(key, cx, |window, cx| {
        let state = cx.new(|cx| {
            let mut state = ReviewDiffState::new(files(PATCH), cx);
            state.fold_viewed([MOD, LOCAL], cx);
            state.scroll_to_thread("thread-pointed", &place, window, cx);
            state
        });
        (state, crate::Highlight::new())
    });
    let (state, highlight) = shown.read(cx).clone();
    div()
        .size_full()
        .child(
            ReviewDiff::new(key, &state, review_diff_labels())
                .split(split)
                .thread(at, move |_, _| tokio_thread_pointed("thread-pointed", Some(&highlight)))
                .viewed([SharedString::from(MOD)])
                .on_viewed(|_, _, _, _| {})
                .on_comment(|_, _, _| {})
                .on_comment_file(|_, _, _| {}),
        )
        .into_any_element()
}

/// The pull request's last three files, as from a forge that sent no patch for its test file
/// (too large): the file's header, Viewed, and why in place of its lines; `mod.rs` and
/// `local.rs` viewed (folded). `harness.rs`, first, is left out to keep the story short.
fn review_diff_not_shown(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("rd-not-shown", cx, |_, cx| {
        let files = files(PATCH).into_iter().map(|file| {
            if file.path.as_ref() == TEST {
                ReviewFile::not_shown(TEST, FileStatus::Modified, "Too large to show.")
            } else {
                file
            }
        });
        let mut state = ReviewDiffState::new(files.skip(1), cx);
        state.fold_viewed([MOD, LOCAL], cx);
        state
    });
    div()
        .size_full()
        .child(
            ReviewDiff::new("rd-not-shown", &state, review_diff_labels())
                .viewed([SharedString::from(MOD), SharedString::from(LOCAL)])
                .on_viewed(|_, _, _, _| {})
                .on_comment(|_, _, _| {})
                .on_comment_file(|_, _, _| {}),
        )
        .into_any_element()
}

/// Two languages highlighted, on the lines kept, added and removed: podman-desktop/podman-desktop
/// #20288's parser (TypeScript) and tokio-rs/tokio#8870's `harness.rs` (Rust).
fn review_diff_highlighted(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("rd-highlighted", cx, |_, cx| {
        let rust = files(PATCH).into_iter().take(1);
        let typescript = files(PATCH_PD_20288).into_iter().skip(1);
        ReviewDiffState::new(typescript.chain(rust), cx)
    });
    div()
        .size_full()
        .child(
            ReviewDiff::new("rd-highlighted", &state, review_diff_labels())
                .on_viewed(|_, _, _, _| {})
                .on_comment_file(|_, _, _| {}),
        )
        .into_any_element()
}

/// podman-desktop/podman-desktop#20288's parser (TypeScript), its long lines in a narrow pane:
/// cut at the pane's edge, or wrapped (`wrap`), a wrapped line's number on its first line.
fn review_diff_long_lines(key: &'static str, split: bool, wrap: bool, window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state(key, cx, |_, cx| {
        ReviewDiffState::new(files(PATCH_PD_20288).into_iter().skip(1), cx)
    });
    div()
        .size_full()
        .child(
            ReviewDiff::new(key, &state, review_diff_labels())
                .split(split)
                .wrap_lines(wrap),
        )
        .into_any_element()
}

/// A dependency bump in `Cargo.lock` and a line added to `.zshrc`: highlighted as TOML and as
/// Bash, though neither has an extension that says so.
fn review_diff_highlighted_by_name(window: &mut Window, cx: &mut App) -> AnyElement {
    modified_files(
        "rd-by-name",
        &[
            (
                "Cargo.lock",
                concat!(
                    "@@ -1,5 +1,5 @@\n",
                    " [[package]]\n",
                    " name = \"memchr\"\n",
                    "-version = \"2.7.4\"\n",
                    "+version = \"2.7.5\"\n",
                    " source = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
                    "-checksum = \"78ca9ab1\"\n",
                    "+checksum = \"32a282da\"\n",
                ),
            ),
            (
                "home/.zshrc",
                concat!(
                    "@@ -1,2 +1,3 @@\n",
                    " export EDITOR=\"nvim\"\n",
                    "+alias gs='git status --short'\n",
                    " [ -f \"$HOME/.cargo/env\" ] && . \"$HOME/.cargo/env\"\n",
                ),
            ),
        ],
        window,
        cx,
    )
}

/// A diff of `files` (path, patch), every file modified, keyed `id`.
fn modified_files(
    id: &'static str,
    files: &[(&'static str, &'static str)],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let files = files.to_vec();
    let state = window.use_keyed_state(id, cx, move |_, cx| {
        ReviewDiffState::new(
            files
                .iter()
                .map(|(path, patch)| ReviewFile::new(*path, FileStatus::Modified, *patch)),
            cx,
        )
    });
    div()
        .size_full()
        .child(ReviewDiff::new(id, &state, review_diff_labels()))
        .into_any_element()
}

/// C, C++, `CMake` and Make, each highlighted (#638): `.hh` and `.mk` by the kit's guess.
fn review_diff_c_cpp_builds(window: &mut Window, cx: &mut App) -> AnyElement {
    modified_files(
        "rd-c-cpp",
        &[
            (
                "src/ring.c",
                concat!(
                    "@@ -10,3 +10,3 @@\n",
                    " size_t ring_free(const struct ring *r) {\n",
                    "-    return r->cap - r->len;\n",
                    "+    return r->len > r->cap ? 0 : r->cap - r->len;\n",
                    " }\n",
                ),
            ),
            (
                "include/ring.hh",
                concat!(
                    "@@ -4,3 +4,3 @@\n",
                    " template <typename T>\n",
                    "-class Ring {\n",
                    "+class Ring final {\n",
                    "   std::vector<T> items_;\n",
                ),
            ),
            (
                "CMakeLists.txt",
                concat!(
                    "@@ -1,3 +1,3 @@\n",
                    "-cmake_minimum_required(VERSION 3.16)\n",
                    "+cmake_minimum_required(VERSION 3.20)\n",
                    " project(ring LANGUAGES C CXX)\n",
                    " add_library(ring src/ring.c)\n",
                ),
            ),
            (
                "build/flags.mk",
                concat!(
                    "@@ -1,4 +1,5 @@\n",
                    " CFLAGS += -Wall -Wextra\n",
                    "+CFLAGS += -fsanitize=address\n",
                    " \n",
                    " ring.o: src/ring.c\n",
                    " \t$(CC) $(CFLAGS) -c $< -o $@\n",
                ),
            ),
        ],
        window,
        cx,
    )
}

/// HTML and CSS, each highlighted (#638).
fn review_diff_html_css(window: &mut Window, cx: &mut App) -> AnyElement {
    modified_files(
        "rd-html-css",
        &[
            (
                "web/index.html",
                concat!(
                    "@@ -3,3 +3,4 @@\n",
                    "   <meta charset=\"utf-8\">\n",
                    "+  <meta name=\"viewport\" content=\"width=device-width\">\n",
                    "   <link rel=\"stylesheet\" href=\"site.css\">\n",
                    " </head>\n",
                ),
            ),
            (
                "web/site.css",
                concat!(
                    "@@ -1,3 +1,3 @@\n",
                    " body {\n",
                    "-  font-family: sans-serif;\n",
                    "+  font-family: system-ui, sans-serif;\n",
                    " }\n",
                ),
            ),
        ],
        window,
        cx,
    )
}

/// tokio-rs/tokio#8755's thread on the whole of `time_alt.rs`.
fn file_thread(id: &'static str) -> ReviewThread {
    ReviewThread::new(id, "Thread on time_alt.rs", review_thread_labels())
        .comment(
            Comment::new(part(id, "darksonn"), "Darksonn")
                .role("Member")
                .time(RelativeTime::new(part(id, "t1"), "1mo", "7 November 2026, 17:55"))
                .body(Markdown::new(
                    part(id, "b1"),
                    "These tests are pretty complex. I think we can simplify to\n\n```rs\n\
                     #[tokio::test(start_paused = true)]\nasync fn poll_after_completion() {\n    \
                     let timer = time::sleep(ms(1));\n    tokio::pin!(timer);\n\n    for _ in 0..1024 {\n        \
                     timer.as_mut().await;\n    }\n}\n```",
                )),
        )
        .comment(
            Comment::new(part(id, "vladimir"), "Vladimir-Pirotskiy")
                .role("Author")
                .time(RelativeTime::new(part(id, "t2"), "3w", "17 November 2026, 20:19"))
                .body(Markdown::new(
                    part(id, "b2"),
                    "Done, `time_sleep.rs` now has this test in place of the two. I kept the same loop in \
                     `time_alt.rs` so the alternative timer is still covered. I can drop that one if you prefer \
                     a single test.",
                )),
        )
        .excerpt("These tests are pretty complex. I think we can simplify to")
        .reactions(samples::GITHUB.reactions, reactions_labels())
        .on_react(|_, _, _, _| {})
        .on_toggle(|_, _, _| {})
        .on_reply(|_, _| {})
        .on_resolve(|_, _| {})
}

/// tokio-rs/tokio#8755's resolved thread on `sleep.rs`: folded, as Hide resolved folds it.
fn resolved_thread(id: &'static str) -> ReviewThread {
    ReviewThread::new(id, "Thread on sleep.rs line 138", review_thread_labels())
        .comment(
            Comment::new(part(id, "vilgotf"), "vilgotf")
                .role("Member")
                .time(RelativeTime::new(part(id, "t1"), "1mo", "4 November 2026, 12:19"))
                .body(Markdown::new(
                    part(id, "b1"),
                    "I would prefer not to itemize the reasons why `Pending` may be spuriously returned.",
                )),
        )
        .comment(
            Comment::new(part(id, "vladimir"), "Vladimir-Pirotskiy")
                .role("Author")
                .time(RelativeTime::new(part(id, "t2"), "3w", "17 November 2026, 20:19"))
                .body(Markdown::new(part(id, "b2"), "Done, I took your wording as is.")),
        )
        .excerpt("I would prefer not to itemize the reasons why Pending may be spuriously returned.")
        .reactions(samples::GITHUB.reactions, reactions_labels())
        .on_react(|_, _, _, _| {})
        .resolved(true)
        .collapsed(ThreadVisibility::Unresolved.folds(true))
        .on_toggle(|_, _, _| {})
        .on_reply(|_, _| {})
        .on_resolve(|_, _| {})
}

/// tokio-rs/tokio#8755: a comment on the whole of `time_alt.rs` under its header, before its
/// first change; the resolved thread on `sleep.rs` folded.
fn review_file_comment(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("rd-file", cx, |_, cx| ReviewDiffState::new(files(PATCH_8755), cx));
    div()
        .size_full()
        .child(
            ReviewDiff::new("rd-file", &state, review_diff_labels())
                .thread(ReviewLine::new(SLEEP, Side::New, 138), |_, _| {
                    resolved_thread("thread-sleep")
                })
                .file_thread(TIME_ALT, |_, _| file_thread("thread-time-alt"))
                .on_viewed(|_, _, _, _| {})
                .on_comment(|_, _, _| {})
                .on_comment_file(|_, _, _| {}),
        )
        .into_any_element()
}

fn review_threads(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(tokio_thread("thread"))
        .child(tokio_pending("pending"))
        .into_any_element()
}

/// Folded threads: one line each, who started it, how it starts, its replies.
/// A folded thread started by a bot named as GitLab names a project's bot, resolved, with a reply,
/// as narrow as a side panel: the name gives way, cut at its end, and its tag and count keep their
/// room.
fn review_thread_long_author(_: &mut Window, _: &mut App) -> AnyElement {
    const BODY: &str = "Integration test for pr group passed.";
    div()
        .w(crate::tokens::Width::Side)
        .child(
            ReviewThread::new("thread-bot", "Thread on harness.rs line 87", review_thread_labels())
                .comment(
                    Comment::new("thread-bot-0", "group_191354_bot_7efa53e22c1fdd8684781a8522a1658d")
                        .body(crate::Label::new(BODY)),
                )
                .comment(Comment::new("thread-bot-1", "Darksonn").body(crate::Label::new("Thanks.")))
                .excerpt(BODY)
                .resolved(true)
                .collapsed(true)
                .on_toggle(|_, _, _| {}),
        )
        .into_any_element()
}

fn review_threads_collapsed(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(tokio_thread("thread-folded").collapsed(true))
        .child(resolved_thread("thread-resolved"))
        .child(tokio_pending("pending-folded").collapsed(true))
        .into_any_element()
}

/// Threads whose comment a link was followed to: open, open and resolved, then folded, open and
/// resolved, each folded one's line standing for its comment.
fn review_threads_highlighted(window: &mut Window, cx: &mut App) -> AnyElement {
    let highlight = window.use_keyed_state("thread-highlight", cx, |_, _| crate::Highlight::new());
    let highlight = highlight.read(cx).clone();
    let thread = |id: &'static str| tokio_thread_pointed(id, Some(&highlight));
    div()
        .flex()
        .flex_col()
        .child(thread("pointed-open"))
        .child(thread("pointed-resolved").resolved(true))
        .child(thread("pointed-folded").collapsed(true))
        .child(thread("pointed-folded-resolved").resolved(true).collapsed(true))
        .into_any_element()
}

/// tokio-rs/tokio#8757, as mattiapitossi sees it: Daksh14's comment has two thumbs up, one of
/// them theirs; ADD-SP's has a thumbs up and a heart, someone else's. The choice is open on it.
fn review_reactions(_: &mut Window, _: &mut App) -> AnyElement {
    let daksh = ReviewThread::new("thread-driver", "Thread on driver.rs", review_thread_labels())
        .comment_reactions(
            Comment::new("daksh14", "Daksh14")
                .role("Contributor")
                .time(RelativeTime::new("daksh14-time", "1mo", "6 November 2026, 20:10"))
                .body(Markdown::new(
                    "daksh14-body",
                    "@mattiapitossi if io-uring setup fails on runtime construction then we should fallback to \
                     `epoll` or normal syscall everywhere",
                )),
            [ReactionCount::new(github("+1"), 2, true)],
        )
        .reactions(samples::GITHUB.reactions, reactions_labels())
        .on_react(|_, _, _, _| {});
    let add_sp = ReviewThread::new("thread-op", "Thread on op.rs line 96", review_thread_labels())
        .comment_reactions(
            Comment::new("add-sp", "ADD-SP")
                .role("Member")
                .time(RelativeTime::new("add-sp-time", "10d", "29 November 2026, 15:35"))
                .body(Markdown::new(
                    "add-sp-body",
                    "We should add assertion here if this is must have, this can give us the most \
                     straightforward error message during the trouble shooting.\n\nOtherwise, this may panic \
                     during the poll, which is hard to trace back.",
                )),
            [
                ReactionCount::new(github("+1"), 1, false),
                ReactionCount::new(github("heart"), 1, false),
            ],
        )
        .reactions(samples::GITHUB.reactions, reactions_labels())
        .picker_open(0)
        .on_react(|_, _, _, _| {});
    div().flex().flex_col().child(daksh).child(add_sp).into_any_element()
}

/// A GitLab comment's reactions: none given yet, the choice open on GitLab's own set, wider than
/// GitHub's.
fn review_reactions_gitlab(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .child(
            Reactions::new("reactions-gitlab", samples::GITLAB.reactions, reactions_labels())
                .on_react(|_, _, _| {})
                .default_open(true),
        )
        .into_any_element()
}

/// The review's "⋯" menu, open at its button after Finish review: Hide resolved chosen.
fn review_threads_menu(window: &mut Window, cx: &mut App) -> AnyElement {
    let summary = window.use_keyed_state("menu-summary", cx, TextareaState::new);
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(Space::Sm)
        .child(
            FinishReview::new("menu-finish", &summary, super::finish_review::finish_review_labels())
                .pending([PendingComment::new(
                    "harness.rs:87",
                    "Could DropRef live beside RawTask, so that wake_by_ref can use the same guard?",
                )])
                .on_submit(|_, _, _| {}),
        )
        .child(
            ReviewOptions::new("options", review_options_labels())
                .threads(ThreadVisibility::Unresolved)
                .on_threads(|_, _, _| {})
                .default_open(true),
        )
        .into_any_element()
}
