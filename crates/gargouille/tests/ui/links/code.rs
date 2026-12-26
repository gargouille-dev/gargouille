//! A link to a file, a commit or a comment on the code opens the review there (#1091).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::{ItemKey, ItemLink, ItemType, Reason};
use gargouille_source::SourceKind;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window};

use super::{
    MISSING, at_the_top, chips, choose_in_chip_menu, click_chip, discussed, long_discussion, talk_about, tinted,
};
use crate::support::{
    FIRST_COMMIT, Fake, HEAD_COMMIT, SOURCES, TempDir, click, comment_saying, engine, entry, field_focused, focused,
    forge_actions, header_in_view, key, label_of, long_file, open_workspace, palette_find, palette_open, palette_rows,
    press, review_changes, review_part, review_states, row_id, said, setup, shown, start_again, tab_to, tab_to_field,
    wait_until, with_shell,
};

const REVIEW_MISSING: &str = "review-pointed-missing";

const REVIEW_TAB: &str = "Review · acme/widget#1";

/// The link to pull request 1's page `tail` ("files#r401").
fn page_link(tail: &str) -> String {
    format!("https://example.com/acme/widget/pull/1/{tail}")
}

/// The link to the file at `path` of pull request 1.
fn file_link(path: &str) -> String {
    let anchor = gargouille_github::GitHub.file_anchor(path).unwrap();
    page_link(&format!("files#diff-{anchor}"))
}

/// A thread on line `line` of `path`, saying `comments` (id, words).
fn thread_on(id: &str, path: &str, line: Option<u32>, comments: &[(&str, &str)]) -> gargouille_model::ReviewThread {
    gargouille_model::ReviewThread {
        id: id.into(),
        path: path.into(),
        side: gargouille_model::Side::New,
        line,
        start_line: None,
        outdated: line.is_none(),
        resolved: false,
        comments: comments
            .iter()
            .map(|(id, body)| comment_saying(id, body, 2_000))
            .collect(),
    }
}

/// Three long files, the last one renamed. Threads: `t1` far down in `src/lib.rs`, resolved (401,
/// and 402 its reply), `t2` further (403), `t3` whose line is gone (404), `t4` on a line the patch
/// doesn't show (405), `t5` on a file left out (406).
fn long_changes() -> gargouille_model::Changes {
    let mut renamed = long_file("src/new name.rs");
    renamed.status = gargouille_model::FileStatus::Renamed;
    renamed.old_path = Some("src/old.rs".into());
    let mut resolved = thread_on(
        "t1",
        "src/lib.rs",
        Some(80),
        &[("401", "Why `u8`?"), ("402", "It fits.")],
    );
    resolved.resolved = true;
    gargouille_model::Changes {
        files: vec![long_file("docs/guide.rs"), long_file("src/lib.rs"), renamed],
        threads: vec![
            resolved,
            thread_on("t2", "src/lib.rs", Some(110), &[("403", "Used twice.")]),
            thread_on("t3", "src/new name.rs", None, &[("404", "On a line gone since.")]),
            thread_on("t4", "src/new name.rs", Some(4000), &[("405", "Far from the change.")]),
            thread_on("t5", "src/left-out.rs", Some(1), &[("406", "Not read.")]),
        ],
        files_left_out: None,
        ..review_changes()
    }
}

/// A session's conversation whose first message holds `links`, pull request 1's changes being
/// [`long_changes`]. The chips are found by [`chips`], in order.
fn talk_of_review(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    links: &[String],
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    if fake.changes.lock().unwrap().is_none() {
        *fake.changes.lock().unwrap() = Some(long_changes());
    }
    let (window, workspace, _) = talk_about(cx, dir, fake, None, &links.join(" then "));
    wait_until(cx, window, |window, _| {
        chips(window, "acme/widget#1").len() >= links.len()
    });
    (window, workspace)
}

/// Clicks the `nth` link of the conversation, its tab in front again.
fn follow(cx: &mut TestAppContext, window: AnyWindowHandle, workspace: &gpui_kit::Entity<Workspace>, nth: usize) {
    with_shell(cx, window, workspace, |shell, window, cx| shell.activate(0, window, cx));
    click_chip(cx, window, "acme/widget#1", nth);
}

/// The window's tabs, without what a review switches between (one column or two, a list or a tree).
fn tabs_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, bool)> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let switches = [gpui_kit::ElementId::from("review"), "review-mode".into()];
        window
            .find_all_by_role(Role::Tab)
            .into_iter()
            .filter(|tab| !tab.path().iter().any(|id| switches.contains(id)))
            .map(|tab| (tab.label().unwrap_or_default().to_owned(), tab.selected() == Some(true)))
            .collect()
    })
    .unwrap()
}

fn thread_comment(thread: &str, nth: usize) -> String {
    format!("review-thread-{thread}-{nth}-comment")
}

/// Whether `id` is drawn inside the change, whole.
fn in_the_change(window: &Window, id: &str) -> bool {
    let Some(change) = window.try_find("review-changes") else {
        return false;
    };
    let change = change.bounds();
    window.try_find(id.to_owned()).is_some_and(|element| {
        let at = element.bounds();
        at.top() >= change.top() && at.bottom() <= change.bottom()
    })
}

/// Whether the change shows the file at `path` first: its header at the top.
fn file_on_top(window: &Window, path: &str) -> bool {
    let Some(change) = window.try_find("review-changes") else {
        return false;
    };
    let change = change.bounds();
    header_in_view(window, path)
        && window
            .find(review_part("review-changes", &format!("viewed-{path}")))
            .bounds()
            .top()
            < change.top() + Pixels::from(40.)
}

/// Whether `src/lib.rs`, on top of the change, is unfolded: the next file is then out of sight.
fn lib_unfolded(window: &Window) -> bool {
    !header_in_view(window, "src/new name.rs")
}

/// Whether the change itself has the keys.
fn change_focused(cx: &mut TestAppContext, window: AnyWindowHandle, workspace: &gpui_kit::Entity<Workspace>) -> bool {
    let (_, state) = review_states(cx, workspace);
    cx.update_window(window, |_, window, cx| {
        gpui_kit::Focusable::focus_handle(state.read(cx), cx).is_focused(window)
    })
    .unwrap()
}

/// Scrolls the change by `by`, up when positive, as the user's wheel does: what hears of it does
/// before the next frame (`TestWindowExt::scroll` draws one first).
fn wheel_change(cx: &mut TestAppContext, window: AnyWindowHandle, by: f32) {
    let position = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find("review-changes").bounds().center()
        })
        .unwrap();
    for event in [
        gpui_kit::InputEvent::to_platform_input(gpui_kit::MouseMoveEvent {
            position,
            ..Default::default()
        }),
        gpui_kit::InputEvent::to_platform_input(gpui_kit::ScrollEvent {
            position,
            delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(Pixels::ZERO, Pixels::from(by))),
            ..Default::default()
        }),
    ] {
        cx.update_window(window, |_, window, cx| window.dispatch_event(event, cx))
            .unwrap();
    }
    cx.run_until_parked();
}

/// Scrolls the change up to its top, as the user does.
fn scroll_change_to_top(cx: &mut TestAppContext, window: AnyWindowHandle) {
    wheel_change(cx, window, 100_000.);
}

/// Holds the next read of the changes until the sender says.
fn hold_changes(fake: &Arc<Fake>) -> futures::channel::oneshot::Sender<()> {
    let (read, held) = futures::channel::oneshot::channel();
    *fake.held_changes.lock().unwrap() = Some(held);
    read
}

fn ranges_read(fake: &Arc<Fake>) -> Vec<gargouille_model::ChangeRange> {
    fake.changes_read.lock().unwrap().clone()
}

fn commit_alone(sha: &str) -> gargouille_model::ChangeRange {
    gargouille_model::ChangeRange::Commits {
        first: sha.into(),
        last: sha.into(),
    }
}

#[gpui_kit::test]
fn a_link_to_a_code_comment_opens_the_review_at_it_and_never_fights_the_user(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [page_link("files#r402")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    let reply = thread_comment("t1", 1);

    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| in_the_change(window, &reply));
    assert_eq!(tabs_open(cx, window).last(), Some(&(REVIEW_TAB.to_owned(), true)));
    assert_eq!(tabs_open(cx, window).len(), 2, "the item's own tab stays closed");
    cx.update_window(window, |_, window, _| {
        assert!(tinted(window, &reply), "the comment itself");
        assert!(!tinted(window, &thread_comment("t1", 0)), "not the one before it");
        assert_eq!(
            window.find(reply.clone()).description(),
            Some("The comment the link leads to")
        );
    })
    .unwrap();
    assert!(
        change_focused(cx, window, &workspace),
        "the arrows scroll on from there"
    );
    assert_eq!(ranges_read(&fake), [gargouille_model::ChangeRange::All], "read once");

    // The user reads elsewhere: what is around changes, the review opened plainly again: no jump.
    cx.executor().advance_clock(Duration::from_secs(10));
    scroll_change_to_top(cx, window);
    assert!(!shown(cx, window, reply.clone()));
    click(cx, window, review_part("review-files", "docs/guide.rs/viewed"));
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_review(key(1), window, cx);
    });
    for _ in 0..10 {
        cx.run_until_parked();
        assert!(!shown(cx, window, reply.clone()), "no jump back");
    }

    // The same link again does it again.
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| in_the_change(window, &reply));
    assert!(cx.update_window(window, |_, window, _| tinted(window, &reply)).unwrap());
    assert_eq!(tabs_open(cx, window).len(), 2);
    assert_eq!(
        ranges_read(&fake).len(),
        1,
        "what is shown has it: nothing is read again"
    );
}

#[gpui_kit::test]
fn a_thread_pointed_at_is_open_whatever_the_user_folded_and_writes_no_choice(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [page_link("files#r401"), page_link("files#r403")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    let (first, second) = (thread_comment("t1", 0), thread_comment("t2", 0));
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| in_the_change(window, &first));

    // Folded by hand; then every thread by the menu: each time the link opens it.
    click(cx, window, review_part("review-thread-t1", "head"));
    assert!(!shown(cx, window, first.clone()));
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| in_the_change(window, &first));
    click(cx, window, review_part("review-options", "trigger"));
    wait_until(cx, window, |window, _| {
        window.try_find(review_part("review-options", "hide-all")).is_some()
    });
    click(cx, window, review_part("review-options", "hide-all"));
    wait_until(cx, window, |window, _| window.try_find(first.clone()).is_none());
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| in_the_change(window, &first));

    // The other thread follows the menu still, until a link leads to it; the first stays open.
    wheel_change(cx, window, -400.);
    wait_until(cx, window, |window, _| window.try_find("review-thread-t2").is_some());
    assert!(!shown(cx, window, second.clone()), "hidden, as the menu says");
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| in_the_change(window, &second));
}

#[gpui_kit::test]
fn a_thread_without_a_line_shown_is_on_its_file(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [page_link("files#r404"), page_link("files#r405")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    for (nth, thread) in ["t3", "t4"].into_iter().enumerate() {
        follow(cx, window, &workspace, nth);
        let comment = thread_comment(thread, 0);
        wait_until(cx, window, |window, _| {
            in_the_change(window, &comment) && tinted(window, &comment)
        });
        assert!(!shown(cx, window, REVIEW_MISSING));
        assert!(
            cx.update_window(window, |_, window, _| file_on_top(window, "src/new name.rs"))
                .unwrap(),
            "under its file's header"
        );
    }
}

#[gpui_kit::test]
fn a_link_to_a_file_opens_the_review_at_it_unfolded_from_the_keyboard_too(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [file_link("src/lib.rs"), file_link("src/new name.rs")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    let chip = cx
        .update_window(window, |_, window, _| chips(window, "acme/widget#1")[0].clone())
        .unwrap();
    tab_to(cx, window, &chip);
    press(cx, window, "enter");
    wait_until(cx, window, |window, _| file_on_top(window, "src/lib.rs"));
    assert!(change_focused(cx, window, &workspace));
    let (tree, _) = review_states(cx, &workspace);
    let selected = |cx: &mut TestAppContext| cx.update(|cx| tree.read(cx).selected());
    assert_eq!(
        selected(cx).as_deref(),
        Some("src/lib.rs"),
        "the files at the left say it"
    );

    // Viewed, so folded: opened again, still marked viewed.
    click(cx, window, review_part("review-changes", "viewed-src/lib.rs"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("1 of 3 viewed")
    });
    scroll_change_to_top(cx, window);
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| {
        file_on_top(window, "src/lib.rs") && lib_unfolded(window)
    });
    assert_eq!(
        cx.update_window(window, |_, window, _| said(
            window,
            review_part("review-files", "viewed")
        ))
        .unwrap()
        .as_deref(),
        Some("1 of 3 viewed")
    );
    // Marked viewed again, it folds: a link no longer holds it open.
    click(cx, window, review_part("review-files", "src/lib.rs/viewed"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("0 of 3 viewed")
    });
    click(cx, window, review_part("review-files", "src/lib.rs/viewed"));
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("1 of 3 viewed") && !lib_unfolded(window)
    });

    // A file renamed, by its new path; the last one: as far up as the change goes.
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| header_in_view(window, "src/new name.rs"));
    assert_eq!(selected(cx).as_deref(), Some("src/new name.rs"));
    assert!(!shown(cx, window, REVIEW_MISSING));
}

/// The files viewed are read apart from the changes: known after, they fold but the one a link
/// just opened.
#[gpui_kit::test]
fn a_file_viewed_and_pointed_at_is_unfolded_as_the_review_first_opens(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &[file_link("src/lib.rs")]);
    let files = gargouille::state::ReviewFiles::new(long_changes());
    for (at, path) in [(0, "docs/guide.rs"), (1, "src/lib.rs")] {
        let version = files.versions[at].clone();
        futures::executor::block_on(engine(cx, &workspace).set_file_viewed(key(1), path.into(), Some(version)))
            .unwrap();
    }
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| {
        said(window, review_part("review-files", "viewed")).as_deref() == Some("2 of 3 viewed")
    });
    wait_until(cx, window, |window, _| {
        file_on_top(window, "src/lib.rs") && lib_unfolded(window)
    });
}

#[gpui_kit::test]
fn a_link_to_a_commit_reviews_it_alone_and_one_to_the_files_all_of_them(cx: &mut TestAppContext) {
    use gargouille_model::ChangeRange;

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [
        page_link("commits/2222222"),
        page_link("files"),
        page_link(&format!("changes/{FIRST_COMMIT}")),
        page_link("commits"),
        page_link("files#r401"),
    ];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake), [ChangeRange::All, commit_alone(HEAD_COMMIT)]);
    assert!(change_focused(cx, window, &workspace));
    let covered = |cx: &mut TestAppContext| label_of(cx, window, review_part("review-commits", "trigger"));
    assert!(covered(cx).contains("2222222"), "{}", covered(cx));

    // Its commits known, another one is read at once; so are all of them.
    follow(cx, window, &workspace, 2);
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake).last(), Some(&commit_alone(FIRST_COMMIT)));
    assert_eq!(ranges_read(&fake).len(), 3);
    // The commits have no page here: the review as it is, its picker listing them.
    follow(cx, window, &workspace, 3);
    assert_eq!(tabs_open(cx, window).last(), Some(&(REVIEW_TAB.to_owned(), true)));
    assert_eq!(ranges_read(&fake).len(), 3);
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake).last(), Some(&ChangeRange::All));

    // A comment on the code is shown over all commits, from one of them too.
    follow(cx, window, &workspace, 0);
    follow(cx, window, &workspace, 4);
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));
    assert_eq!(ranges_read(&fake).last(), Some(&ChangeRange::All));
    assert!(!shown(cx, window, REVIEW_MISSING));
}

#[gpui_kit::test]
fn what_the_review_does_not_have_is_said_once_it_is_read_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [
        file_link("src/gone.rs"),
        page_link("commits/3333333"),
        page_link("files#r999"),
        page_link("files#r406"),
        page_link("files#r401"),
    ];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    for (nth, words) in [
        "The file you followed a link to isn't among those shown here.",
        "The commit you followed a link to isn't among those of this change.",
        "The comment you followed a link to isn't among those shown here.",
        "The comment you followed a link to isn't among those shown here.",
    ]
    .into_iter()
    .enumerate()
    {
        let reads = ranges_read(&fake).len();
        let read = hold_changes(&fake);
        follow(cx, window, &workspace, nth);
        wait_until(cx, window, |_, _| fake.held_changes.lock().unwrap().is_none());
        assert!(!shown(cx, window, REVIEW_MISSING), "being read: not said to be missing");
        read.send(()).unwrap();
        wait_until(cx, window, |window, _| window.try_find(REVIEW_MISSING).is_some());
        assert_eq!(ranges_read(&fake).len(), reads + 1, "read once for it");
        cx.update_window(window, |_, window, _| {
            let note = window.find(REVIEW_MISSING);
            assert_eq!(note.role(), Some(Role::Status));
            assert!(note.label().unwrap().starts_with(words), "{:?}", note.label());
            assert!(
                window.try_find("review-changes").is_some(),
                "over the review all the same"
            );
        })
        .unwrap();
        let open = gpui_kit::ElementId::from(format!("{REVIEW_MISSING}-action"));
        tab_to(cx, window, &open);
        press(cx, window, "enter");
        assert_eq!(cx.opened_url().as_ref(), Some(&links[nth]));
    }
    click(cx, window, format!("{REVIEW_MISSING}-close"));
    assert!(!shown(cx, window, REVIEW_MISSING));

    // Gone too once another link leads somewhere, or the review alone is asked for.
    follow(cx, window, &workspace, 2);
    wait_until(cx, window, |window, _| window.try_find(REVIEW_MISSING).is_some());
    follow(cx, window, &workspace, 4);
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));
    assert!(!shown(cx, window, REVIEW_MISSING));
    follow(cx, window, &workspace, 2);
    wait_until(cx, window, |window, _| window.try_find(REVIEW_MISSING).is_some());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_review(key(1), window, cx);
    });
    assert!(!shown(cx, window, REVIEW_MISSING));
}

#[gpui_kit::test]
fn a_change_with_no_file_left_still_says_what_is_not_there(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.changes.lock().unwrap() = Some(gargouille_model::Changes {
        files: Vec::new(),
        ..long_changes()
    });
    let (window, _) = talk_of_review(cx, &dir, &fake, &[file_link("src/lib.rs")]);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find("review-none").is_some());
    assert!(shown(cx, window, REVIEW_MISSING));
}

/// The review open since a while: what came after it was read is looked for at its source.
#[gpui_kit::test]
fn a_comment_and_a_commit_newer_than_the_review_read_are_found_by_reading_it_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [
        page_link("files#r401"),
        page_link("files#r407"),
        page_link("commits/4444444"),
        page_link("commits/2222222"),
    ];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));

    // Pushed by force since: the head is another commit.
    let pushed = "4444444444444444444444444444444444444444";
    let mut changes = long_changes();
    changes
        .threads
        .push(thread_on("t6", "src/lib.rs", Some(60), &[("407", "Just now.")]));
    changes.commits[1].sha = pushed.into();
    *fake.changes.lock().unwrap() = Some(changes);
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t6", 0)));
    assert!(!shown(cx, window, REVIEW_MISSING));
    follow(cx, window, &workspace, 2);
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake).last(), Some(&commit_alone(pushed)));

    // Gone while the review still lists it: said over the review read whole, not a failure.
    *fake.changes.lock().unwrap() = Some(long_changes());
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));
    follow(cx, window, &workspace, 2);
    wait_until(cx, window, |window, _| window.try_find(REVIEW_MISSING).is_some());
    assert!(!shown(cx, window, "review-failed"));
    assert_eq!(ranges_read(&fake).last(), Some(&gargouille_model::ChangeRange::All));
    // The commits it has now are known.
    follow(cx, window, &workspace, 3);
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake).last(), Some(&commit_alone(HEAD_COMMIT)));
    assert!(!shown(cx, window, REVIEW_MISSING));
}

#[gpui_kit::test]
fn a_review_that_failed_to_load_is_read_again_by_a_link_and_a_retry_still_leads_there(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [page_link("files#r401"), page_link("commits/2222222")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    fake.refuse_changes.store(true, Ordering::SeqCst);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    assert!(
        !shown(cx, window, REVIEW_MISSING),
        "not read: nothing is said to be gone"
    );
    let reads = ranges_read(&fake).len();
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    assert_eq!(
        ranges_read(&fake).len(),
        reads + 1,
        "once: a failure asks for nothing by itself"
    );

    fake.refuse_changes.store(false, Ordering::SeqCst);
    click(cx, window, "review-retry");
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));

    fake.refuse_changes.store(true, Ordering::SeqCst);
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    fake.refuse_changes.store(false, Ordering::SeqCst);
    click(cx, window, "review-retry");
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake).last(), Some(&commit_alone(HEAD_COMMIT)));
}

/// A known commit out of reach (offline, the forge down) is not one the change lost: it is what is
/// read again, not the whole change.
#[gpui_kit::test]
fn a_commit_that_could_not_be_read_is_the_one_read_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [page_link("files#r401"), page_link("commits/2222222")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));
    let reads = ranges_read(&fake).len();
    let since = |fake: &Arc<Fake>| ranges_read(fake).split_off(reads);
    let head = commit_alone(HEAD_COMMIT);

    fake.refuse_changes.store(true, Ordering::SeqCst);
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    assert_eq!(since(&fake), std::slice::from_ref(&head), "the commit alone, once");
    assert!(!shown(cx, window, REVIEW_MISSING));

    // The link again reads it again.
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| window.try_find("review-failed").is_some());
    assert_eq!(since(&fake), [head.clone(), head.clone()]);

    // So does the page's own button, and it leads there.
    fake.refuse_changes.store(false, Ordering::SeqCst);
    click(cx, window, "review-retry");
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(since(&fake), [head.clone(), head.clone(), head]);
    assert!(!shown(cx, window, REVIEW_MISSING));
}

#[gpui_kit::test]
fn the_user_choosing_commits_or_leaving_is_not_brought_back_by_a_link_still_looked_for(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let links = [page_link("files#r401"), page_link("files#r999")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);

    // Left while it loads: the keys stay where the user types, the review waits at the comment.
    let read = hold_changes(&fake);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |_, _| fake.held_changes.lock().unwrap().is_none());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(0, window, cx);
    });
    tab_to_field(cx, window, "session-composer");
    read.send(()).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.review(&key(1)).unwrap().read(cx).changes_state().is_some()
    });
    assert!(field_focused(cx, window, "session-composer"), "no key taken");
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(1, window, cx);
    });
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));

    // Other commits chosen: what a link looked for there no longer matters.
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| window.try_find(REVIEW_MISSING).is_some());
    click(cx, window, review_part("review-commits", "trigger"));
    wait_until(cx, window, |window, _| {
        window.try_find(review_part("review-commits", "menu")).is_some()
    });
    click(cx, window, review_part("review-commits", "commit-1"));
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert_eq!(ranges_read(&fake).last(), Some(&commit_alone(FIRST_COMMIT)));
    assert!(!shown(cx, window, REVIEW_MISSING));
}

#[gpui_kit::test]
fn a_review_tab_that_comes_back_opens_where_a_link_leads(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &[page_link("files#r401")]);
    let comment = thread_comment("t1", 0);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| in_the_change(window, &comment));
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(0, window, cx);
    });
    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| {
        in_the_change(window, &comment) && tinted(window, &comment)
    });
    assert_eq!(tabs_open(cx, window).len(), 2, "the tab that waited");

    // What a link pointed at is of the moment: back again, the review alone.
    let (window, _) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    assert!(!shown(cx, window, comment));
}

#[gpui_kit::test]
fn the_menu_opens_a_code_link_in_the_review_which_offers_its_sources_verdicts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let (window, _) = talk_of_review(cx, &dir, &fake, &[page_link("files#r401")]);
    choose_in_chip_menu(cx, window, "acme/widget#1 (code comment)", "Open");
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));
    assert_eq!(tabs_open(cx, window).last(), Some(&(REVIEW_TAB.to_owned(), true)));
    // The item was never opened: its review knows what may be said all the same.
    click(cx, window, review_part("review-finish", "trigger"));
    wait_until(cx, window, |window, _| {
        let radios = window.find_all_by_role(Role::RadioButton);
        radios.iter().filter_map(|radio| radio.label()).collect::<Vec<_>>() == ["Approve"]
    });
}

#[gpui_kit::test]
fn a_code_link_pasted_in_the_palette_opens_the_review_there_and_gives_it_the_keys(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.changes.lock().unwrap() = Some(long_changes());
    fake.found.lock().unwrap().push(entry(7, Reason::Mention).item);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    // Loaded, then shown already; the last one is not stored.
    for link in [
        page_link("files#r401"),
        file_link("src/lib.rs"),
        page_link("files#r401").replace("/1/", "/7/"),
    ] {
        palette_find(cx, window, &link);
        wait_until(cx, window, |window, _| !palette_rows(window, "link").is_empty());
        cx.simulate_keystrokes(window, "enter");
        wait_until(cx, window, |window, _| {
            if link.contains("diff-") {
                file_on_top(window, "src/lib.rs")
            } else {
                in_the_change(window, &thread_comment("t1", 0))
            }
        });
        assert!(focused(cx, window, &"review-changes".into()), "{link}");
        assert!(!cx.update_window(window, |_, window, _| palette_open(window)).unwrap());
    }
    assert_eq!(
        tabs_open(cx, window),
        [
            (REVIEW_TAB.to_owned(), false),
            ("Review · acme/widget#7".to_owned(), true)
        ]
    );
    drop(workspace);
}

#[gpui_kit::test]
fn a_code_link_to_what_is_no_change_opens_the_item(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let issue = ItemKey::issue("fake", "example.com", "acme/widget", 9);
    let mut listed = entry(9, Reason::Author);
    listed.item.key = issue.clone();
    listed.item.item_type = ItemType::Issue;
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), listed];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    for target in [
        gargouille_model::LinkTarget::Files,
        gargouille_model::LinkTarget::File("ab".into()),
        gargouille_model::LinkTarget::Commit("2222222".into()),
        gargouille_model::LinkTarget::Commits,
        gargouille_model::LinkTarget::CodeComment("401".into()),
        gargouille_model::LinkTarget::Comment("401".into()),
    ] {
        let link = ItemLink {
            key: issue.clone(),
            target: Some(target),
            url: "https://example.com/acme/widget/issues/9#note_401".into(),
        };
        with_shell(cx, window, &workspace, |shell, window, cx| {
            shell.show_item(link, window, cx);
        });
        wait_until(cx, window, |window, _| window.try_find("item-panel").is_some());
        for _ in 0..5 {
            cx.run_until_parked();
        }
        assert_eq!(tabs_open(cx, window).len(), 1, "its tab alone");
    }
    assert_eq!(ranges_read(&fake), [], "no review");
}

/// GitLab's links don't tell a comment on the code from another: the conversation is asked first,
/// the review only when it is not there.
#[gpui_kit::test]
fn a_comment_that_may_be_on_the_code_is_found_in_the_conversation_or_in_the_review(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let note = |id: &str| format!("https://example.com/acme/widget/pull/1#note_{id}");
    let links = [note("101"), note("401"), note("999")];
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &links);
    let in_the_code = thread_comment("t1", 0);

    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| at_the_top(window, "comment-0"));
    assert_eq!(ranges_read(&fake), [], "the conversation has it: no review is read");
    assert_eq!(tabs_open(cx, window).len(), 2);

    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| {
        in_the_change(window, &in_the_code) && tinted(window, &in_the_code)
    });
    assert_eq!(tabs_open(cx, window).last(), Some(&(REVIEW_TAB.to_owned(), true)));
    // The item's panel says nothing of it, and does not send there again.
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(1, window, cx);
    });
    wait_until(cx, window, |window, _| window.try_find("item-panel").is_some());
    assert!(!shown(cx, window, MISSING));
    assert!(tabs_open(cx, window)[1].1, "it stays in front");

    // Known to be there now: straight to it.
    let details = fake.details_read.load(Ordering::SeqCst);
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| in_the_change(window, &in_the_code));
    assert_eq!(fake.details_read.load(Ordering::SeqCst), details);

    // In neither: said where it was looked for last.
    follow(cx, window, &workspace, 2);
    wait_until(cx, window, |window, _| window.try_find(REVIEW_MISSING).is_some());
    assert!(tabs_open(cx, window).last().unwrap().1);
}

/// GitLab keeps the comments on the code in the conversation too, and says which they are: a link
/// to one leads to its line, read already or not.
#[gpui_kit::test]
fn a_comment_on_the_code_in_the_conversation_too_opens_the_review_at_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut said = long_discussion();
    said.push(gargouille_model::Comment {
        on_code: true,
        ..comment_saying("401", "Why `u8`?", 6000)
    });
    *fake.details.lock().unwrap() = Some(discussed(said));
    let note = |id: &str| format!("https://example.com/acme/widget/pull/1#note_{id}");
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &[note("401"), note("101")]);
    let in_the_code = thread_comment("t1", 0);

    // The item not read yet: its panel finds out, and gives it to the review.
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| {
        in_the_change(window, &in_the_code) && tinted(window, &in_the_code)
    });
    assert_eq!(tabs_open(cx, window).last(), Some(&(REVIEW_TAB.to_owned(), true)));

    // Another one of the conversation is still shown there.
    follow(cx, window, &workspace, 1);
    wait_until(cx, window, |window, _| at_the_top(window, "comment-0"));

    // Read, its review closed: straight to it, the item asked nothing.
    with_shell(cx, window, &workspace, |shell, window, cx| shell.close(2, window, cx));
    let details = fake.details_read.load(Ordering::SeqCst);
    follow(cx, window, &workspace, 0);
    wait_until(cx, window, |window, _| in_the_change(window, &in_the_code));
    assert_eq!(fake.details_read.load(Ordering::SeqCst), details);
}

/// The user went elsewhere while the conversation was read: no tab opens over what they do. The
/// review opens as they come back to the item.
#[gpui_kit::test]
fn a_comment_looked_for_never_takes_the_user_away_from_another_tab(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let note = "https://example.com/acme/widget/pull/1#note_401".to_owned();
    let (window, workspace) = talk_of_review(cx, &dir, &fake, &[note]);
    let (read, held) = futures::channel::oneshot::channel();
    *fake.held_details.lock().unwrap() = Some(held);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |_, _| fake.held_details.lock().unwrap().is_none());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(0, window, cx);
    });
    read.send(()).unwrap();
    futures::executor::block_on(engine(cx, &workspace).refresh_details(key(1))).unwrap();
    for _ in 0..20 {
        cx.run_until_parked();
    }
    assert_eq!(tabs_open(cx, window).len(), 2, "no tab opened");
    assert!(tabs_open(cx, window)[0].1, "the user's stays in front");
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(1, window, cx);
    });
    wait_until(cx, window, |window, _| in_the_change(window, &thread_comment("t1", 0)));
}
