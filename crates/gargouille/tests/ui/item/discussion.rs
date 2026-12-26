//! An item's discussion: its order, the comments that arrive, the editor and whom it mentions.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille_model::{Action, Reason, Section};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window};

use super::{closing_links, issue_actions, open_issue, write_comment};
use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, child_of, click, comment_written, details_with_comment, entry, label_of, open,
    open_appearance, open_with_actions, performed, pull_request_details, row_id, setup, tab_to, wait_until, written_by,
};

#[gpui_kit::test]
fn a_comment_from_the_editor_is_posted_and_the_editor_empties(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "Looks good");
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |_, _| {
        performed(&fake)
            == [Action::Comment {
                body: "Looks good".into(),
            }]
    });
    wait_until(cx, window, |window, _| comment_written(window).as_deref() == Some(""));
}

#[gpui_kit::test]
fn a_bots_comment_starts_folded_and_what_the_user_folds_or_opens_is_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(pull_request_details());
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("comment-1").is_some());
    let shown = |cx: &mut TestAppContext, comment: &str| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let toggle = window.find(child_of(comment, "toggle"));
            (
                toggle.label().map(str::to_owned),
                toggle.expanded(),
                window.try_find(format!("{comment}-body")).is_some(),
            )
        })
        .unwrap()
    };
    // ci-bot's comment is one line, its first words; grace's reads whole.
    assert_eq!(
        shown(cx, "comment-1"),
        (Some("Show ci-bot's comment".to_owned()), Some(false), false)
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            written_by(window, child_of("comment-1", "excerpt")).as_deref(),
            Some("Coverage: 87%")
        );
    })
    .unwrap();
    assert_eq!(
        shown(cx, "comment-0"),
        (Some("Fold grace's comment".to_owned()), Some(true), true)
    );

    // The user opens the bot's and folds grace's: kept as the item's discussion, and read back.
    cx.update_window(window, |_, window, cx| {
        window.click(child_of("comment-1", "toggle"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("comment-1-body").is_some());
    cx.update_window(window, |_, window, cx| {
        window.click(child_of("comment-0", "toggle"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("comment-0-body").is_none());
    assert_eq!(
        shown(cx, "comment-1"),
        (Some("Fold ci-bot's comment".to_owned()), Some(true), true)
    );
    assert_eq!(
        shown(cx, "comment-0"),
        (Some("Show grace's comment".to_owned()), Some(false), false)
    );
}

/// How far under the discussion's top the element `id` is drawn now.
fn in_discussion(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Pixels {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id.to_owned()).bounds().top() - window.find(child_of("item-discussion", "header")).bounds().top()
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_discussion_reads_newest_first_under_the_editor(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // As a forge's timeline reads now: the newest comment first, the oldest last.
        let authors: Vec<_> = window
            .find_all_by_role(Role::Comment)
            .iter()
            .filter_map(|comment| comment.label().map(str::to_owned))
            .collect();
        assert_eq!(authors, ["ci-bot", "grace"]);
        let (editor, newest, oldest) = (
            window.find("item-comment").bounds(),
            window.find("comment-1").bounds(),
            window.find("comment-0").bounds(),
        );
        assert!(
            editor.bottom() <= newest.top(),
            "the editor is above the newest comment"
        );
        assert!(
            newest.bottom() <= oldest.top(),
            "the newest comment is above the oldest"
        );
    })
    .unwrap();
}

/// The comments' authors, top to bottom.
fn comment_authors(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::Comment)
        .iter()
        .filter_map(|comment| comment.label().map(str::to_owned))
        .collect()
}

/// Settings › Appearance's discussion order toggle `n` (0: newest first, 1: oldest first).
fn order_toggle(n: usize) -> gpui_kit::ElementId {
    gpui_kit::ElementId::from(("appearance-discussion-order", n))
}

#[gpui_kit::test]
fn the_discussions_order_is_chosen_in_settings_not_on_the_page(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // Nothing in the discussion chooses anything: no group, nothing pressed.
        let discussion = gpui_kit::ElementId::from("item-discussion".to_owned());
        let chooses: Vec<_> = window
            .elements()
            .into_iter()
            .filter(|element| element.path().contains(&discussion))
            .filter(|element| element.role() == Some(Role::Group) || element.checked().is_some())
            .collect();
        assert!(chooses.is_empty(), "nothing on the page chooses the order: {chooses:?}");
        assert_eq!(
            comment_authors(window),
            ["ci-bot", "grace"],
            "newest first, the default"
        );
    })
    .unwrap();
    let settings = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, settings);
    cx.update_window(settings, |_, window, cx| {
        window.render_frame(cx);
        let row = window.find("appearance-discussion-order");
        assert_eq!(row.label(), Some("Order of the discussion"));
        assert_eq!(
            row.description(),
            Some("Newest first puts the comment box on top. Oldest first reads top to bottom, the box at the end."),
            "what both orders do"
        );
        assert!(
            row.path()
                .contains(&gpui_kit::ElementId::from("appearance-layout-rows".to_owned())),
            "with the text and layout"
        );
        let group = window.find("appearance-discussion-order-choice");
        assert_eq!(group.role(), Some(Role::Group));
        assert_eq!(group.label(), Some("Order of the discussion"));
        let (newest, oldest) = (window.find(order_toggle(0)), window.find(order_toggle(1)));
        assert_eq!(
            (newest.label(), oldest.label()),
            (Some("Newest first"), Some("Oldest first"))
        );
        assert_eq!(
            (newest.checked(), oldest.checked()),
            (Some(true), Some(false)),
            "the default, as a forge reads now"
        );
    })
    .unwrap();
    click(cx, settings, order_toggle(1));
    cx.run_until_parked();
    cx.update_window(settings, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(order_toggle(1)).checked(), Some(true));
        assert_eq!(window.find(order_toggle(0)).checked(), Some(false));
    })
    .unwrap();
    let written = std::fs::read_to_string(dir.0.join("settings.toml")).unwrap();
    assert!(
        written.contains("[discussion]\norder = \"oldest-first\""),
        "kept: {written}"
    );
    // The open item follows at once, drawn again of itself.
    cx.update_window(window, |_, window, _| {
        assert_eq!(comment_authors(window), ["grace", "ci-bot"], "the oldest first");
        let (oldest, newest, editor) = (
            window.find("comment-0").bounds(),
            window.find("comment-1").bounds(),
            window.find("item-comment").bounds(),
        );
        assert!(oldest.bottom() <= newest.top());
        assert!(newest.bottom() <= editor.top(), "the editor under the newest comment");
    })
    .unwrap();
    // And back: the default is no key.
    click(cx, settings, order_toggle(0));
    cx.run_until_parked();
    cx.update_window(window, |_, window, _| {
        assert_eq!(comment_authors(window), ["ci-bot", "grace"], "every window");
    })
    .unwrap();
    let written = std::fs::read_to_string(dir.0.join("settings.toml")).unwrap();
    assert!(!written.contains("discussion"), "{written}");
}

#[gpui_kit::test]
fn the_appearance_page_follows_the_discussions_order_set_elsewhere(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, window);
    let other = open(cx, setup(&dir, &fake, SOURCES));
    open_appearance(cx, other);
    click(cx, other, order_toggle(1));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(order_toggle(1)).checked(), Some(true), "every window");
    })
    .unwrap();
}

#[gpui_kit::test]
fn oldest_first_a_comment_arriving_waits_and_moves_nothing_read(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n\n[discussion]\norder = \"oldest-first\"\n",
    )
    .unwrap();
    let window = open_with_actions(cx, &dir, &fake);
    let (oldest, newest) = (
        in_discussion(cx, window, "comment-0"),
        in_discussion(cx, window, "comment-1"),
    );
    assert!(oldest < newest);
    *fake.details.lock().unwrap() = Some(details_with_comment("Merged it locally, works."));
    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    wait_until(cx, window, |window, _| window.try_find("item-discussion-new").is_some());
    assert_eq!(in_discussion(cx, window, "comment-0"), oldest);
    assert_eq!(in_discussion(cx, window, "comment-1"), newest, "nothing read moves");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // Where what came will show: after the newest comment drawn, right above the editor.
        let new = window.find("item-discussion-new");
        assert!(
            !new.path().contains(&child_of("item-discussion", "header")),
            "not in the title, far from where they come"
        );
        assert!(window.find("comment-1").bounds().bottom() <= new.bounds().top());
        assert!(new.bounds().bottom() <= window.find("item-comment").bounds().top());
    })
    .unwrap();
    // Below the margin's fold here: reached from the keyboard.
    tab_to(cx, window, &"item-discussion-new".into());
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("comment-1").bounds().bottom() <= window.find("comment-2").bounds().top());
        assert!(
            window.find("comment-2").bounds().bottom() <= window.find("item-comment").bounds().top(),
            "the newest last, right above the editor"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_comment_arriving_waits_above_and_moves_nothing_read(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    let (newest, oldest) = (
        in_discussion(cx, window, "comment-1"),
        in_discussion(cx, window, "comment-0"),
    );
    // Someone comments; the item is read again.
    *fake.details.lock().unwrap() = Some(details_with_comment("Merged it locally, works."));
    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    wait_until(cx, window, |window, _| window.try_find("item-discussion-new").is_some());
    // What was being read stays where it was in the discussion: the new comment waits behind a
    // button in its title (what the click said shows above the discussion, not in it).
    assert_eq!(in_discussion(cx, window, "comment-1"), newest);
    assert_eq!(in_discussion(cx, window, "comment-0"), oldest);
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("comment-2").is_none(), "not drawn yet");
        let new = window.find("item-discussion-new");
        assert_eq!(new.role(), Some(Role::Button));
        assert_eq!(new.label(), Some("Show 1 new comment"));
        assert!(
            new.path()
                .contains(&gpui_kit::ElementId::from("item-discussion".to_owned())),
            "in the discussion's title"
        );
    })
    .unwrap();
    // Asked for from the keyboard, it comes first, under the editor, which takes the focus.
    tab_to(cx, window, &"item-discussion-new".into());
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("item-discussion-new").is_none());
        assert!(
            gpui_kit::base::test_support::snapshots(window).iter().any(|element| {
                element.focused() == Some(true)
                    && element.role() == Some(Role::MultilineTextInput)
                    && element
                        .path()
                        .contains(&gpui_kit::ElementId::Name("item-comment".into()))
            }),
            "the focus goes to the editor, not nowhere"
        );
        assert!(window.find("item-comment").bounds().bottom() <= window.find("comment-2").bounds().top());
        assert!(window.find("comment-2").bounds().bottom() <= window.find("comment-1").bounds().top());
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_comment_just_posted_shows_at_once_under_the_editor(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    // The source has it once posted.
    *fake.details.lock().unwrap() = Some(details_with_comment("Looks good"));
    write_comment(cx, window, "Looks good");
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("comment-2").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("item-discussion-new").is_none(),
            "the writer sees it, no button"
        );
        assert!(window.find("item-comment").bounds().bottom() <= window.find("comment-2").bounds().top());
    })
    .unwrap();
}

#[gpui_kit::test]
fn opening_an_item_shows_the_comments_said_since_it_was_last_read(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    // Closed, then someone comments: what is stored has two comments, the source three.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    cx.run_until_parked();
    *fake.details.lock().unwrap() = Some(details_with_comment("Merged it locally, works."));
    click(cx, window, row_id(1));
    // Nothing was read yet: all of them, the newest first, none waiting.
    wait_until(cx, window, |window, _| {
        window.try_find("comment-2").is_some() || window.try_find("item-discussion-new").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("item-discussion-new").is_none(),
            "nothing waits on opening"
        );
        assert!(window.find("comment-2").bounds().bottom() <= window.find("comment-1").bounds().top());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_comment_that_comes_after_ones_own_that_did_not_still_waits(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    // Posted, but the source does not have it yet when read again.
    let read = fake.details_read.load(Ordering::SeqCst);
    write_comment(cx, window, "Looks good");
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    wait_until(cx, window, |window, _| comment_written(window).as_deref() == Some(""));
    // Done writing: the next action can start.
    wait_until(cx, window, |window, _| {
        window.find("item-action-rerun_failed").disabled() != Some(true)
    });
    // Someone else's comment, later, waits.
    *fake.details.lock().unwrap() = Some(details_with_comment("Merged it locally, works."));
    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    wait_until(cx, window, |window, _| window.try_find("item-discussion-new").is_some());
    cx.update_window(window, |_, window, _| assert!(window.try_find("comment-2").is_none()))
        .unwrap();
}

#[gpui_kit::test]
fn a_comment_coming_as_another_goes_still_waits(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    // The oldest taken away and a new one said: as many comments as before.
    let details = details_with_comment("Merged it locally, works.")
        .into_iter()
        .map(|section| match section {
            Section::Discussion(mut discussion) => {
                discussion.comments.remove(0);
                discussion.total = discussion.total.map(|total| total - 1);
                Section::Discussion(discussion)
            }
            other => other,
        })
        .collect();
    *fake.details.lock().unwrap() = Some(details);
    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    wait_until(cx, window, |window, _| window.try_find("item-discussion-new").is_some());
    cx.update_window(window, |_, window, _| {
        let authors: Vec<_> = window
            .find_all_by_role(Role::Comment)
            .iter()
            .filter_map(|comment| comment.label().map(str::to_owned))
            .collect();
        assert_eq!(authors, ["ci-bot"], "the new one waits; the one taken away is gone");
    })
    .unwrap();
}

#[gpui_kit::test]
fn reply_quotes_the_comment_in_the_editor(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_issue(cx, &dir, &fake, closing_links(), issue_actions());
    wait_until(cx, window, |window, _| window.try_find("comment-0-reply").is_some());
    assert_eq!(label_of(cx, window, "comment-0-reply"), "Reply to grace");
    // Shown on hover, as the mockup has it.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.hover("comment-0", cx);
        window.render_frame(cx);
        window.click("comment-0-reply", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        comment_written(window).as_deref() == Some("> It crashes on start.\n> Every time.\n\n@grace ")
    });
    assert_eq!(performed(&fake), [], "nothing is posted before the user does");
}

#[gpui_kit::test]
fn reply_keeps_what_is_already_written(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_issue(cx, &dir, &fake, closing_links(), issue_actions());
    wait_until(cx, window, |window, _| window.try_find("comment-0-reply").is_some());
    write_comment(cx, window, "A draft");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.hover("comment-0", cx);
        window.render_frame(cx);
        window.click("comment-0-reply", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        comment_written(window).as_deref() == Some("A draft\n\n> It crashes on start.\n> Every time.\n\n@grace ")
    });
}

#[gpui_kit::test]
fn the_comment_just_posted_is_linked_from_the_margin(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.receipt_link.lock().unwrap() = Some("https://example.com/acme/widget/pull/1#comment-5".into());
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "Looks good");
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("item-action-result-link").is_some()
    });
    cx.update_window(window, |_, window, _| {
        let link = window.find("item-action-result-link");
        assert_eq!(link.role(), Some(Role::Link));
        assert_eq!(link.label(), Some("See it on the web"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_participants_are_offered_after_an_at(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "@");
    let mut offered = Vec::new();
    wait_until(cx, window, |window, _| {
        offered = window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .filter_map(|option| option.label().map(str::to_owned))
            .filter(|label| label.contains('@'))
            .collect();
        !offered.is_empty()
    });
    for who in ["someone", "grace", "alan"] {
        assert!(
            offered.iter().any(|label| label.contains(&format!("@{who}"))),
            "{who} in {offered:?}"
        );
    }
    assert!(
        !offered.iter().any(|label| label.contains("ci-bot")),
        "a bot is no one to mention: {offered:?}"
    );
}

/// A person the fake's search finds: `handle`, read as itself, called `name`.
fn found_person(handle: &str, name: &str) -> gargouille_source::Person {
    gargouille_source::Person {
        handle: handle.into(),
        shown: Some(handle.into()),
        mention: format!("@{handle}"),
        name: Some(name.into()),
        avatar: None,
    }
}

/// The people the `@` list offers, as shown, and the one selected.
fn offered_people(window: &Window) -> (Vec<String>, Option<String>) {
    // Those of the `@` list: the other lists' options are items.
    let options: Vec<_> = window
        .find_all_by_role(Role::ListBoxOption)
        .into_iter()
        .filter(|option| option.label().is_some_and(|label| label.starts_with('@')))
        .collect();
    let names = options
        .iter()
        .filter_map(|option| option.label().map(str::to_owned))
        .collect();
    let selected = options
        .iter()
        .find(|option| option.selected() == Some(true))
        .and_then(|option| option.label().map(str::to_owned));
    (names, selected)
}

/// Every list option's name in the window.
fn option_labels(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListBoxOption)
        .iter()
        .filter_map(|option| option.label().map(str::to_owned))
        .collect()
}

/// Whether the `@` list says it is searching `forge`.
fn searching(window: &Window, forge: &str) -> bool {
    let said = format!("Searching {forge}…");
    window
        .find_all_by_role(Role::Status)
        .iter()
        .any(|status| status.label() == Some(said.as_str()) && status.visible())
}

/// `@` searches the item's forge as the user types, once they pause: the people already seen
/// show at once, a searching row under them; those found join under them, each once, and what
/// was selected stays selected.
#[gpui_kit::test]
fn at_searches_the_forges_people_after_a_pause_the_known_ones_first(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.people.lock().unwrap() = vec![
        found_person("grant", "Grant Imahara"),
        found_person("grace", "Grace Hopper"),
    ];
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "@g");
    cx.update_window(window, |_, window, cx| window.input("r", cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (names, selected) = offered_people(window);
        assert!(
            names.iter().any(|name| name.contains("@grace")),
            "known at once: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.contains("@grant")),
            "not found yet: {names:?}"
        );
        assert!(
            selected.as_ref().is_some_and(|selected| selected.contains("@grace")),
            "{names:?} {selected:?}"
        );
        assert!(searching(window, "Fake"), "a searching row");
    })
    .unwrap();
    assert!(fake.people_asked.lock().unwrap().is_empty(), "not asked before a pause");

    cx.executor().advance_clock(Duration::from_millis(300));
    wait_until(cx, window, |window, _| !searching(window, "Fake"));
    assert_eq!(
        *fake.people_asked.lock().unwrap(),
        ["gr"],
        "once, for what was typed last"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (names, selected) = offered_people(window);
        let grace = names.iter().filter(|name| name.contains("@grace")).count();
        assert_eq!(grace, 1, "each person once: {names:?}");
        let (at_grace, at_grant) = (
            names.iter().position(|name| name.contains("@grace")),
            names.iter().position(|name| name.contains("@grant")),
        );
        assert!(
            at_grace < at_grant && at_grant.is_some(),
            "found under the known: {names:?}"
        );
        assert!(
            selected.is_some_and(|selected| selected.contains("@grace")),
            "the selection stays"
        );
    })
    .unwrap();
}

/// A search that fails ends its searching row, and the people already seen stay.
#[gpui_kit::test]
fn a_failed_people_search_ends_its_searching_row(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.people_error.lock().unwrap() = Some("HTTP 500".into());
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "@gr");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(searching(window, "Fake"));
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_millis(300));
    wait_until(cx, window, |window, _| !searching(window, "Fake"));
    assert_eq!(*fake.people_asked.lock().unwrap(), ["gr"]);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(offered_people(window).0.iter().any(|name| name.contains("@grace")));
    })
    .unwrap();
}

/// A bare `@` searches nothing, and an `@` left before the pause ends is never asked.
#[gpui_kit::test]
fn a_bare_at_or_one_left_before_the_pause_asks_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "@");
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!searching(window, "Fake"), "nothing typed after it");
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.input("gr", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    assert!(fake.people_asked.lock().unwrap().is_empty(), "never asked");
}

/// People who join the discussion while a comment is written are offered at once, and the draft
/// stays as it was.
#[gpui_kit::test]
fn people_who_join_while_a_comment_is_written_are_offered_and_the_draft_stays(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "Draft for ");
    let mut details = details_with_comment("I can look at it.");
    if let Some(Section::Discussion(discussion)) = details
        .iter_mut()
        .find(|section| matches!(section, Section::Discussion(_)))
        && let Some(comment) = discussion.comments.last_mut()
    {
        comment.author = "zoe".into();
    }
    *fake.details.lock().unwrap() = Some(details);
    let read = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > read);
    cx.run_until_parked();
    write_comment(cx, window, "@zo");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            comment_written(window).as_deref(),
            Some("Draft for @zo"),
            "the draft stays"
        );
        let (names, _) = offered_people(window);
        assert!(names.iter().any(|name| name.contains("@zoe")), "{names:?}");
    })
    .unwrap();
}

/// A person the forge knows by an account id only (Jira Cloud) is listed by name and posted as
/// the source mentions them.
#[gpui_kit::test]
fn a_person_found_is_posted_as_their_sources_mention(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.people.lock().unwrap() = vec![gargouille_source::Person {
        handle: "5b10ac8d".into(),
        shown: None,
        mention: "[~accountid:5b10ac8d]".into(),
        name: Some("Ada Lovelace".into()),
        avatar: None,
    }];
    let window = open_with_actions(cx, &dir, &fake);
    write_comment(cx, window, "cc @ada");
    cx.executor().advance_clock(Duration::from_millis(300));
    wait_until(cx, window, |window, _| {
        option_labels(window).iter().any(|name| name.contains("Ada Lovelace"))
    });
    cx.update_window(window, |_, window, cx| {
        assert!(
            !option_labels(window).iter().any(|name| name.contains("5b10ac8d")),
            "never by its account id"
        );
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.press("secondary-enter", cx))
        .unwrap();
    wait_until(cx, window, |_, _| {
        performed(&fake)
            == [Action::Comment {
                body: "cc [~accountid:5b10ac8d] ".into(),
            }]
    });
}
