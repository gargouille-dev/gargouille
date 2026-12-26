//! A link to a comment opens the margin at it (#1090).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille_model::Reason;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window};

use super::{
    MISSING, at_the_top, chips, choose_in_chip_menu, click_chip, discussed, long_discussion, sixty_lines, talk_about,
    tinted,
};
use crate::support::{
    Fake, PICTURE, SOURCES, TempDir, child_of, click, comment_saying, engine, entry, image_link, key, label_of,
    link_of, margin, open_with_palette, painted, palette_find, palette_rows, press, row_id, setup, shown, start_again,
    tab_to, tabs, wait_for_preview, wait_until,
};

/// The link to pull request `item` at `target`, as GitHub writes them.
fn link_at(item: u64, target: &str) -> String {
    format!("https://example.com/acme/widget/pull/{item}#{target}")
}

/// Whether `text` is drawn, a paragraph or a line.
fn says(window: &Window, text: &str) -> bool {
    painted(window).lines().any(|line| line == text)
}

/// Whether `text` is drawn in the next frame.
fn says_now(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        says(window, text)
    })
    .unwrap()
}

/// Scrolls the margin's item up to its top, as the user does.
fn scroll_margin_to_top(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.scroll(
            margin(),
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(Pixels::ZERO, Pixels::from(100_000.))),
            cx,
        );
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_link_to_a_comment_opens_the_margin_at_it_whole_and_again_when_clicked_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let message = format!(
        "{} then {}",
        link_at(1, "issuecomment-101"),
        "https://example.com/acme/widget/pull/1"
    );
    let (window, _, _) = talk_about(cx, &dir, &fake, Some(1), &message);
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    let first_line = cx
        .update_window(window, |_, window, _| {
            assert!(!says(window, "The end of 101"), "cut as the others");
            window.find("item-panel").bounds().top()
        })
        .unwrap();

    click_chip(cx, window, "acme/widget#1", 0);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let comment = window.find("comment-0");
        assert_eq!(comment.bounds().top(), first_line, "its first line at the top");
        assert_eq!(comment.description(), Some("The comment the link leads to"));
        assert!(tinted(window, "comment-0"));
        assert!(!tinted(window, "comment-2"));
        assert!(says(window, "The end of 101"), "whole");
        assert!(!says(window, "The end of 103"), "the others stay cut");
    })
    .unwrap();
    assert_eq!(tabs(cx, window).len(), 1, "in the tab in front");

    // The tint goes; read further, clicked again: at the comment again, on a new tint.
    cx.executor().advance_clock(Duration::from_secs(10));
    scroll_margin_to_top(cx, window);
    cx.update_window(window, |_, window, _| {
        assert!(!tinted(window, "comment-0"));
        assert!(!at_the_top(window, "comment-0"), "the user scrolled");
    })
    .unwrap();
    click_chip(cx, window, "acme/widget#1", 0);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("comment-0").bounds().top(), first_line);
        assert!(tinted(window, "comment-0"), "again");
    })
    .unwrap();

    // The item alone, asked for next: it stays where the user reads it, nothing pointed at.
    scroll_margin_to_top(cx, window);
    click_chip(cx, window, "acme/widget#1", 1);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!at_the_top(window, "comment-0"), "no jump back");
        assert!(!tinted(window, "comment-0"));
        assert_eq!(window.find("comment-0").description(), None);
        assert!(says(window, "The end of 101"), "what it opened stays open");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_link_to_a_comment_shows_another_items_panel_at_it_and_leaves_nothing_behind(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let message = format!(
        "{} and {}",
        link_at(2, "issuecomment-103"),
        "https://example.com/acme/widget/pull/1"
    );
    let (window, workspace, session) = talk_about(cx, &dir, &fake, Some(1), &message);
    futures::executor::block_on(engine(cx, &workspace).link_item(session, key(2))).unwrap();
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());

    click_chip(cx, window, "acme/widget#2", 0);
    wait_until(cx, window, |window, _| at_the_top(window, "comment-2"));
    cx.update_window(window, |_, window, _| {
        assert!(tinted(window, "comment-2"));
        assert_eq!(window.find(link_of(2)).selected(), Some(true), "chosen in the margin");
    })
    .unwrap();
    assert_eq!(tabs(cx, window).len(), 1);

    // Another item, then this one from the margin's list: at its top, nothing pointed at.
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| at_the_top(window, "item-panel"));
    click(cx, window, link_of(2));
    wait_until(cx, window, |window, _| window.try_find("comment-2").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(at_the_top(window, "item-panel"));
        assert!(!tinted(window, "comment-2"));
        assert!(!says(window, "The end of 103"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_link_to_a_comment_of_an_item_not_read_yet_waits_for_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, _, _) = talk_about(cx, &dir, &fake, None, &link_at(1, "pullrequestreview-104"));
    let (read, held) = futures::channel::oneshot::channel();
    *fake.held_details.lock().unwrap() = Some(held);

    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find("item-header").is_some());
    assert_eq!(
        tabs(cx, window).last(),
        Some(&("acme/widget#1".to_owned(), true)),
        "its own tab"
    );
    for _ in 0..20 {
        cx.run_until_parked();
    }
    assert!(!shown(cx, window, MISSING), "being read: not said to be missing");

    read.send(()).unwrap();
    wait_until(cx, window, |window, _| at_the_top(window, "comment-3"));
    cx.update_window(window, |_, window, _| {
        assert!(tinted(window, "comment-3"));
        assert_eq!(
            window.find("comment-3").description(),
            Some("The review the link leads to")
        );
        assert!(says(window, "The end of 104"), "whole");
    })
    .unwrap();

    // Its tab left and come back to: nothing plays again, the place stays.
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-tab");
    cx.simulate_keystrokes(window, "ctrl-tab");
    wait_until(cx, window, |window, _| window.try_find("comment-3").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(!tinted(window, "comment-3"));
        assert!(at_the_top(window, "comment-3"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_bots_folded_comment_opens_when_pointed_at_and_folds_again_when_asked(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, workspace, _) = talk_about(cx, &dir, &fake, Some(1), &link_at(1, "issuecomment-102"));
    wait_until(cx, window, |window, _| window.try_find("comment-1").is_some());
    assert!(!shown(cx, window, "comment-1-body"), "folded");
    let engine = engine(cx, &workspace);
    let folds = || futures::executor::block_on(engine.item(key(1))).unwrap().unwrap().folds;

    click_chip(cx, window, "acme/widget#1", 0);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(at_the_top(window, "comment-1"));
        assert!(says(window, "The end of 102"), "open, whole");
    })
    .unwrap();
    assert_eq!(folds(), [], "a link followed is not the user's choice of folds");

    // The user folds it: folded, kept so.
    click(cx, window, child_of("comment-1", "toggle"));
    wait_until(cx, window, |window, _| window.try_find("comment-1-body").is_none());
    wait_until(cx, window, |_, _| {
        folds()
            == [gargouille_engine::CommentFold {
                comment: "102".into(),
                folded: true,
            }]
    });
    // Followed again, it opens again; folded again, though it was kept so already.
    click_chip(cx, window, "acme/widget#1", 0);
    assert!(shown(cx, window, "comment-1-body"));
    click(cx, window, child_of("comment-1", "toggle"));
    wait_until(cx, window, |window, _| window.try_find("comment-1-body").is_none());
}

#[gpui_kit::test]
fn a_comment_pointed_at_shows_though_the_discussion_was_folded(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, _, _) = talk_about(cx, &dir, &fake, Some(1), &link_at(1, "issuecomment-101"));
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    click(cx, window, child_of("item-discussion", "header"));
    assert!(!shown(cx, window, "comment-0"), "the section is folded");
    click_chip(cx, window, "acme/widget#1", 0);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(at_the_top(window, "comment-0"));
    })
    .unwrap();
    // It still folds and opens.
    scroll_margin_to_top(cx, window);
    click(cx, window, child_of("item-discussion", "header"));
    assert!(!shown(cx, window, "comment-0"));
    click(cx, window, child_of("item-discussion", "header"));
    assert!(shown(cx, window, "comment-0"));
}

#[gpui_kit::test]
fn a_comment_said_since_the_discussion_was_read_shows_when_pointed_at(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let message = format!("{} {}", link_at(1, "issuecomment-106"), link_at(1, "issuecomment-107"));
    let (window, workspace, _) = talk_about(cx, &dir, &fake, Some(1), &message);
    wait_until(cx, window, |window, _| window.try_find("comment-4").is_some());
    let mut comments = long_discussion();
    comments.push(comment_saying("106", &sixty_lines("The end of 106"), 6000));
    *fake.details.lock().unwrap() = Some(discussed(comments.clone()));
    futures::executor::block_on(engine(cx, &workspace).refresh_details(key(1))).unwrap();
    wait_until(cx, window, |window, _| window.try_find("item-discussion-new").is_some());
    assert!(!shown(cx, window, "comment-5"), "held back");

    click_chip(cx, window, "acme/widget#1", 0);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(at_the_top(window, "comment-5"));
        assert!(says(window, "The end of 106"));
        assert!(
            window.try_find("item-discussion-new").is_none(),
            "nothing waits anymore"
        );
    })
    .unwrap();

    // One the app has not read yet: read now, and shown.
    comments.push(comment_saying("107", &sixty_lines("The end of 107"), 7000));
    *fake.details.lock().unwrap() = Some(discussed(comments));
    click_chip(cx, window, "acme/widget#1", 1);
    wait_until(cx, window, |window, _| at_the_top(window, "comment-6"));
    assert!(!shown(cx, window, MISSING));
}

#[gpui_kit::test]
fn a_comment_not_among_those_read_is_said_once_the_item_is_read_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let gone = link_at(1, "issuecomment-7");
    let message = format!(
        "{gone} {} {}",
        link_at(1, "issuecomment-101"),
        link_at(1, "some-anchor")
    );
    let (window, _, _) = talk_about(cx, &dir, &fake, Some(1), &message);
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    // Far down in the discussion, where what is on top is out of sight.
    click_chip(cx, window, "acme/widget#1", 1);
    let (read, held) = futures::channel::oneshot::channel();
    *fake.held_details.lock().unwrap() = Some(held);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |_, _| fake.held_details.lock().unwrap().is_none());
    assert!(!shown(cx, window, MISSING), "looked for at its source first");

    read.send(()).unwrap();
    wait_until(cx, window, |window, _| window.try_find(MISSING).is_some());
    cx.update_window(window, |_, window, _| {
        assert!(at_the_top(window, MISSING), "where the user looks");
        let said = window.find(MISSING);
        assert_eq!(said.role(), Some(Role::Status));
        assert_eq!(
            said.label(),
            Some(
                "The comment you followed a link to isn't among the latest ones read here. \
                 It may be older, or deleted."
            )
        );
    })
    .unwrap();
    // Its link opens from the keyboard too.
    let open = gpui_kit::ElementId::from(format!("{MISSING}-action"));
    tab_to(cx, window, &open);
    press(cx, window, "enter");
    assert_eq!(cx.opened_url(), Some(gone));

    // Dismissed, it is gone; so it is once the item alone is asked for.
    click(cx, window, format!("{MISSING}-close"));
    assert!(!shown(cx, window, MISSING));
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find(MISSING).is_some());
    click_chip(cx, window, "acme/widget#1", 2);
    assert!(!shown(cx, window, MISSING));
}

/// The copy kept has the comment, its source not anymore: the read the item is opened with says so,
/// no other is sent.
#[gpui_kit::test]
fn a_comment_its_source_no_longer_has_is_said_to_be_gone_by_the_read_opening_the_item(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, workspace, _) = talk_about(cx, &dir, &fake, None, &link_at(1, "issuecomment-101"));
    futures::executor::block_on(engine(cx, &workspace).refresh_details(key(1))).unwrap();
    *fake.details.lock().unwrap() = Some(discussed(long_discussion().split_off(1)));
    let (read, held) = futures::channel::oneshot::channel();
    *fake.held_details.lock().unwrap() = Some(held);
    let reads = fake.details_read.load(Ordering::SeqCst);
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| says(window, "The end of 101"));
    read.send(()).unwrap();
    wait_until(cx, window, |window, _| at_the_top(window, MISSING));
    assert!(!says_now(cx, window, "The end of 101"));
    assert_eq!(fake.details_read.load(Ordering::SeqCst), reads + 1, "read once");
}

/// Found once, it is the user's: that it goes later (deleted, or older than the latest ones) is
/// not told out of nowhere, nor looked for.
#[gpui_kit::test]
fn a_comment_found_then_gone_is_not_looked_for_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, workspace, _) = talk_about(cx, &dir, &fake, Some(1), &link_at(1, "issuecomment-101"));
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    click_chip(cx, window, "acme/widget#1", 0);
    assert!(says_now(cx, window, "The end of 101"));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion().split_off(1)));
    futures::executor::block_on(engine(cx, &workspace).refresh_details(key(1))).unwrap();
    let reads = fake.details_read.load(Ordering::SeqCst);
    wait_until(cx, window, |window, _| !says(window, "The end of 101"));
    for _ in 0..20 {
        cx.run_until_parked();
    }
    assert!(!shown(cx, window, MISSING));
    assert_eq!(fake.details_read.load(Ordering::SeqCst), reads);
    // Followed again, it is looked for again.
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find(MISSING).is_some());
}

#[gpui_kit::test]
fn a_comment_that_could_not_be_looked_for_is_not_said_to_be_gone(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let link = link_at(1, "issuecomment-7");
    let (window, _, _) = talk_about(cx, &dir, &fake, Some(1), &link);
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    *fake.refuse_details.lock().unwrap() = Some("the source is down".into());
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| window.try_find(MISSING).is_some());
    let said = label_of(cx, window, MISSING);
    assert!(
        said.starts_with("The comment you followed a link to couldn't be looked for"),
        "{said}"
    );
    assert!(said.contains("the source is down"), "{said}");
    click(cx, window, format!("{MISSING}-action"));
    assert_eq!(cx.opened_url(), Some(link));
}

#[gpui_kit::test]
fn the_keyboard_and_the_menu_open_a_comments_link_at_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, _, _) = talk_about(cx, &dir, &fake, Some(1), &link_at(1, "issuecomment-101"));
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    let chip = cx
        .update_window(window, |_, window, _| chips(window, "acme/widget#1")[0].clone())
        .unwrap();
    tab_to(cx, window, &chip);
    press(cx, window, "enter");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(at_the_top(window, "comment-0") && tinted(window, "comment-0"));
    })
    .unwrap();
    assert_eq!(tabs(cx, window).len(), 1);

    // The menu's Open: its own tab, at the comment too, made then brought forward.
    for _ in 0..2 {
        choose_in_chip_menu(cx, window, "acme/widget#1 (comment)", "Open");
        wait_until(cx, window, |window, _| {
            at_the_top(window, "comment-0") && tinted(window, "comment-0")
        });
        assert_eq!(tabs(cx, window).len(), 2, "its own tab");
        assert!(tabs(cx, window)[1].1);
        cx.executor().advance_clock(Duration::from_secs(10));
        scroll_margin_to_top(cx, window);
        cx.simulate_keystrokes(window, "ctrl-tab");
        wait_until(cx, window, |window, _| !chips(window, "acme/widget#1").is_empty());
    }
}

#[gpui_kit::test]
fn a_comments_images_follow_when_it_is_shown_whole(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let shot = "https://example.com/attachments/shot.png";
    fake.attachments.lock().unwrap().insert(shot.into(), PICTURE.to_vec());
    *fake.details.lock().unwrap() = Some(discussed(vec![comment_saying(
        "101",
        &format!("{}\n\n![Shot]({shot})", sixty_lines("Then:")),
        1000,
    )]));
    let (window, _, _) = talk_about(cx, &dir, &fake, Some(1), &link_at(1, "issuecomment-101"));
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    let link = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| image_link(window, cx, "Shot", 0))
            .unwrap()
    };
    assert!(link(cx).is_none(), "cut before it");
    click_chip(cx, window, "acme/widget#1", 0);
    let shot = link(cx).expect("drawn with the rest");
    tab_to(cx, window, &shot);
    press(cx, window, "enter");
    wait_for_preview(cx, window, "Shot, 2 × 2");
}

#[gpui_kit::test]
fn a_comments_link_pasted_in_the_palette_opens_its_item_at_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    fake.found.lock().unwrap().push(entry(7, Reason::Mention).item);
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    // Stored, then not.
    for item in [1, 7] {
        palette_find(cx, window, &link_at(item, "issuecomment-101"));
        wait_until(cx, window, |window, _| !palette_rows(window, "link").is_empty());
        cx.simulate_keystrokes(window, "enter");
        wait_until(cx, window, |window, _| at_the_top(window, "comment-0"));
        assert_eq!(tabs(cx, window).last(), Some(&(format!("acme/widget#{item}"), true)));
        assert!(
            cx.update_window(window, |_, window, _| tinted(window, "comment-0"))
                .unwrap()
        );
    }
}

/// What a link pointed at is of the moment: a tab that comes back after a restart shows its item
/// alone, and a link followed to a tab not looked at yet still opens it there.
#[gpui_kit::test]
fn a_tab_that_comes_back_points_at_nothing_until_a_link_does(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.details.lock().unwrap() = Some(discussed(long_discussion()));
    let (window, workspace, _) = talk_about(cx, &dir, &fake, None, &link_at(1, "issuecomment-101"));
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| at_the_top(window, "comment-0"));
    // The conversation in front, the item's tab not looked at again.
    cx.simulate_keystrokes(window, "ctrl-tab");
    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    click_chip(cx, window, "acme/widget#1", 0);
    wait_until(cx, window, |window, _| {
        at_the_top(window, "comment-0") && tinted(window, "comment-0")
    });
    assert_eq!(tabs(cx, window).len(), 2, "the tab that waited");

    let (window, _) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("comment-0").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(!tinted(window, "comment-0"));
        assert!(at_the_top(window, "item-panel"));
        assert!(!says(window, "The end of 101"), "cut as the others");
    })
    .unwrap();
}
