//! Items shown in text, live (#159): their chips, their menu, what a link points at.

mod code;
mod comments;

use std::sync::Arc;

use gargouille::Workspace;
use gargouille_model::agent::SessionKey;
use gargouille_model::{Discussion, ItemKey, ItemState, Reason, Section, Timestamp};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use crate::support::{
    Fake, SOURCES, TempDir, child_of, chip_in, chip_of, click, close_menu, comment_saying, engine, engine_of, entry,
    group, key, margin, open_menu, open_workspace, press, row_id, send, setup, start_in_folder, tab_to, tabs,
    wait_until, wait_with_clock, write_agents, write_in_composer,
};

/// Right-clicks the chip of `reference` and chooses `label` in its menu.
fn choose_in_chip_menu(cx: &mut TestAppContext, window: AnyWindowHandle, reference: &str, label: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (_, chip) = chip_of(window, reference).unwrap();
        window.right_click(chip, cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        open_menu(window).iter().any(|item| item == label)
    });
    cx.update_window(window, |_, window, cx| {
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some(label))
            .unwrap();
        window.click(item.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| open_menu(window).is_empty());
}

#[gpui_kit::test]
fn an_item_menu_links_the_item_to_the_session_and_then_unlinks_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    send(
        cx,
        window,
        &workspace,
        session,
        "Look at https://example.com/acme/widget/pull/2",
    );
    wait_until(cx, window, |window, _| chip_of(window, "acme/widget#2").is_some());
    let linked = |cx: &mut TestAppContext| {
        let engine = engine(cx, &workspace);
        futures::executor::block_on(engine.session_links(session))
            .unwrap()
            .into_iter()
            .find(|link| link.item == key(2))
            .map(|link| link.state)
    };

    choose_in_chip_menu(cx, window, "acme/widget#2", "Link to this session");
    // The menu is made when it opens: wait until the session model knows the link.
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let model = shell.active_conversation(cx).unwrap().model;
        model
            .read(cx)
            .links()
            .iter()
            .any(|link| link.item == key(2) && link.state == gargouille_model::agent::LinkState::Linked)
    });
    assert_eq!(
        linked(cx),
        Some(gargouille_model::agent::LinkState::Linked),
        "linked through the engine"
    );

    choose_in_chip_menu(cx, window, "acme/widget#2", "Unlink from this session");
    assert_eq!(
        linked(cx),
        Some(gargouille_model::agent::LinkState::Dismissed),
        "unlinked through the engine"
    );
}

/// A session whose first message is `message`, about the items 1 (its page known) and 2 (its page
/// is no web page), once their chips show.
fn open_with_message(
    cx: &mut TestAppContext,
    dir: &TempDir,
    message: &str,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>, SessionKey) {
    let fake = Arc::new(Fake::default());
    let mut no_page = entry(2, Reason::Author);
    no_page.item.url = "javascript:alert(1)".into();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), no_page];
    write_agents(dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    send(cx, window, &workspace, session, message);
    (window, workspace, session)
}

/// The text in the clipboard.
fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

/// Links to a pull request's comment, file and commit are three chips of one item (#1088): each
/// says what it points at, and its menu copies and opens that very link, as written.
#[gpui_kit::test]
fn a_chip_says_what_its_link_points_at_and_its_menu_copies_and_opens_that_link(cx: &mut TestAppContext) {
    const PULL: &str = "https://example.com/acme/widget/pull/1";
    let comment = format!("{PULL}?a=%2F&b=_x_*y*#issuecomment-8011390040");
    let file = format!("{PULL}/changes#diff-ee9a522875130ee90f582125b5d502af3618bac9fadcba47adec9d15be247914");
    let commit = format!("{PULL}/changes/809ed391ac23c075a5859476c0593c63feeb0bca");
    let anchor = format!("{PULL}#some-anchor");
    let dir = TempDir::new();
    let message = format!("See {comment} on {file} since {commit}");
    let (window, workspace, session) = open_with_message(cx, &dir, &message);

    for (named, link) in [
        ("acme/widget#1 (comment)", &comment),
        ("acme/widget#1 (file)", &file),
        ("acme/widget#1 (commit 809ed39)", &commit),
    ] {
        wait_until(cx, window, |window, _| chip_of(window, named).is_some());
        choose_in_chip_menu(cx, window, named, "Copy link");
        assert_eq!(copied(cx).as_deref(), Some(link.as_str()), "{named}");
        choose_in_chip_menu(cx, window, named, "Open in the browser");
        assert_eq!(cx.opened_url().as_deref(), Some(link.as_str()), "{named}");
    }

    // What the source does not recognise is the item, and still its own link.
    send(cx, window, &workspace, session, &format!("And {anchor}"));
    wait_until(cx, window, |window, _| chip_of(window, "acme/widget#1").is_some());
    choose_in_chip_menu(cx, window, "acme/widget#1", "Copy link");
    assert_eq!(copied(cx), Some(anchor));
}

/// From the keyboard: Shift+F10 on the chip, then the menu's own keys.
#[gpui_kit::test]
fn the_keyboard_copies_and_opens_a_chips_link(cx: &mut TestAppContext) {
    let link = "https://example.com/acme/widget/pull/1#discussion_r5016078994";
    let dir = TempDir::new();
    let (window, _, _) = open_with_message(cx, &dir, &format!("See {link}"));
    let named = "acme/widget#1 (code comment)";
    wait_until(cx, window, |window, _| chip_of(window, named).is_some());
    let chip = cx
        .update_window(window, |_, window, _| chip_of(window, named).unwrap().1)
        .unwrap();
    let choose = |cx: &mut TestAppContext, keys: &str| {
        tab_to(cx, window, &chip);
        cx.simulate_keystrokes(window, "shift-f10");
        wait_until(cx, window, |window, _| !open_menu(window).is_empty());
        cx.simulate_keystrokes(window, keys);
        wait_until(cx, window, |window, _| open_menu(window).is_empty());
    };
    choose(cx, "down down enter");
    assert_eq!(cx.opened_url().as_deref(), Some(link));
    choose(cx, "down down down enter");
    assert_eq!(copied(cx).as_deref(), Some(link));
}

/// An item whose page is not known has nothing to copy nor to open; a link to it has its own.
#[gpui_kit::test]
fn a_link_is_copied_and_opened_when_its_items_page_is_not_known(cx: &mut TestAppContext) {
    let link = "https://example.com/acme/widget/pull/2/commits";
    let dir = TempDir::new();
    let (window, _, _) = open_with_message(cx, &dir, &format!("See {link}"));
    click(cx, window, "place-inbox");
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.right_click(row_id(2), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| !open_menu(window).is_empty());
    let row = cx.update_window(window, |_, window, _| open_menu(window)).unwrap();
    assert!(
        row.iter()
            .all(|item| item != "Open in the browser" && item != "Copy link"),
        "{row:?}"
    );
    close_menu(cx, window);

    let named = "acme/widget#2 (commits)";
    wait_until(cx, window, |window, _| chip_of(window, named).is_some());
    choose_in_chip_menu(cx, window, named, "Open in the browser");
    assert_eq!(cx.opened_url().as_deref(), Some(link));
    choose_in_chip_menu(cx, window, named, "Copy link");
    assert_eq!(copied(cx).as_deref(), Some(link));
}

/// An item named by a reference has no link of its own: its menu, as a row's, has its page.
#[gpui_kit::test]
fn an_item_named_without_a_link_copies_and_opens_its_page(cx: &mut TestAppContext) {
    use gargouille_model::agent::{SessionAbout, StartOptions};

    let page = "https://example.com/acme/widget/pull/2";
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = futures::executor::block_on(engine(cx, &workspace).start_session(
        "fake".into(),
        dir.0.clone(),
        StartOptions {
            about: Some(SessionAbout::Item(key(1))),
            ..StartOptions::default()
        },
    ))
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    send(cx, window, &workspace, session, "Look at #2");
    wait_until(cx, window, |window, _| chip_of(window, "acme/widget#2").is_some());
    choose_in_chip_menu(cx, window, "acme/widget#2", "Open in the browser");
    assert_eq!(cx.opened_url().as_deref(), Some(page));
    choose_in_chip_menu(cx, window, "acme/widget#2", "Copy link");
    assert_eq!(copied(cx).as_deref(), Some(page));
}

/// Sixty paragraphs, more than a comment shows (or a margin holds), the last one `last`.
fn sixty_lines(last: &str) -> String {
    (1..60)
        .map(|line| format!("Paragraph {line}\n\n"))
        .chain([last.to_owned()])
        .collect()
}

/// A discussion of `comments` under a description, as an item's details.
fn discussed(comments: Vec<gargouille_model::Comment>) -> Vec<Section> {
    let total = u32::try_from(comments.len()).ok();
    vec![
        Section::Description("Keeps what was read last.".into()),
        Section::Discussion(Discussion { comments, total }),
    ]
}

/// Five comments, newest first on the page: 101 (long, the oldest, the furthest down), a bot's 102
/// (long), 103 (long), the review 104, 105.
fn long_discussion() -> Vec<gargouille_model::Comment> {
    let mut bots = comment_saying("102", &sixty_lines("The end of 102"), 2000);
    bots.author = "ci-bot".into();
    bots.author_is_bot = true;
    let mut review = comment_saying("review-104", &sixty_lines("The end of 104"), 4000);
    review.review = Some(gargouille_model::CommentReview {
        state: gargouille_model::ReviewState::Approved,
        on_code: 0,
    });
    vec![
        comment_saying("101", &sixty_lines("The end of 101"), 1000),
        bots,
        comment_saying("103", &sixty_lines("The end of 103"), 3000),
        review,
        comment_saying("105", "Thanks!", 5000),
    ]
}

/// Pull requests 1 and 2, their discussion `comments`; the tab of a session, about item `about`
/// when given (then listed in its margin), whose first message is `message`.
fn talk_about(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    about: Option<u64>,
    message: &str,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>, SessionKey) {
    use gargouille_model::agent::{SessionAbout, StartOptions};

    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    write_agents(dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = futures::executor::block_on(engine(cx, &workspace).start_session(
        "fake".into(),
        dir.0.clone(),
        StartOptions {
            about: about.map(|item| SessionAbout::Item(key(item))),
            ..StartOptions::default()
        },
    ))
    .unwrap();
    // Listed: its tab then knows the item it is about.
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let list = shell.sessions().read(cx).list().read(cx);
        list.summary(session).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    send(cx, window, &workspace, session, message);
    wait_until(cx, window, |window, _| {
        !chips(window, "acme/widget#1").is_empty() || !chips(window, "acme/widget#2").is_empty()
    });
    (window, workspace, session)
}

/// The chips drawn for the item `reference`, whatever they point at, in the order of the text.
fn chips(window: &Window, reference: &str) -> Vec<gpui_kit::ElementId> {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter(|node| {
            node.label().is_some_and(|label| {
                label.starts_with(&format!("{reference}, ")) || label.starts_with(&format!("{reference} ("))
            })
        })
        .filter_map(|node| node.path().last().cloned())
        .collect()
}

/// Clicks the `nth` chip of `reference`.
fn click_chip(cx: &mut TestAppContext, window: AnyWindowHandle, reference: &str, nth: usize) {
    wait_until(cx, window, |window, _| chips(window, reference).len() > nth);
    let chip = cx
        .update_window(window, |_, window, _| chips(window, reference)[nth].clone())
        .unwrap();
    click(cx, window, chip);
}

/// Whether `id` is drawn at the top of the margin's item: in its first third.
fn at_the_top(window: &Window, id: &str) -> bool {
    let margin = window.find(margin()).bounds();
    window.try_find(id.to_owned()).is_some_and(|element| {
        let top = element.bounds().top();
        margin.top() <= top && top < margin.top() + margin.size.height / 3.
    })
}

/// Whether the tint of a comment pointed at is behind `comment`.
fn tinted(window: &Window, comment: &str) -> bool {
    window.try_find(child_of(comment, "tint")).is_some()
}

const MISSING: &str = "item-pointed-missing";

/// A plan the agent writes in Markdown names items as its messages do: a bare `#2` is read in
/// the repository of the session's item; `#7`, in no feed, is read by its key once to be shown,
/// however often it is named (#877).
#[gpui_kit::test]
fn a_markdown_plan_names_items_as_the_agents_messages_do(cx: &mut TestAppContext) {
    use gargouille_model::agent::{SessionAbout, StartOptions};

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    let mut unseen = entry(7, Reason::Other).item;
    unseen.title = "In no feed".into();
    fake.found.lock().unwrap().push(unseen);
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = futures::executor::block_on(engine(cx, &workspace).start_session(
        "fake".into(),
        dir.0.clone(),
        StartOptions {
            about: Some(SessionAbout::Item(key(1))),
            ..StartOptions::default()
        },
    ))
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());

    send(cx, window, &workspace, session, "/plan 1. Review #2");
    wait_until(cx, window, |window, _| {
        window
            .elements()
            .iter()
            .any(|element| matches!(element.path().last(), Some(gpui_kit::ElementId::Name(name)) if name.starts_with("session-plan-")))
    });
    wait_until(cx, window, |window, _| {
        chip_in(window, "session-plan-", "acme/widget#2")
    });

    send(cx, window, &workspace, session, "/plan 1. Review #2, then #7");
    wait_with_clock(cx, window, |window, _| {
        chip_in(window, "session-plan-", "acme/widget#7")
    });
    send(cx, window, &workspace, session, "/echo #7 again");
    wait_with_clock(cx, window, |window, _| {
        chip_in(window, "session-text-", "acme/widget#7")
    });
    // Read once to be shown, and once more at the end of the turn whose message names it (a plan
    // is no message). The session's own item, #1, is read again at each turn's end besides.
    let named = || -> Vec<ItemKey> {
        let looked_up = fake.looked_up.lock().unwrap();
        looked_up.iter().filter(|item| **item != key(1)).cloned().collect()
    };
    wait_with_clock(cx, window, |_, _| named().len() >= 2);
    assert_eq!(named(), [key(7), key(7)], "to be shown, then at the turn's end");
}

#[gpui_kit::test]
fn an_item_named_in_a_conversation_shows_its_state_now_and_opens(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);

    send(
        cx,
        window,
        &workspace,
        session,
        "Look at https://example.com/acme/widget/pull/2 and https://example.com/acme/widget/pull/5",
    );
    wait_until(cx, window, |window, _| chip_of(window, "acme/widget#2").is_some());
    cx.update_window(window, |_, window, _| {
        let (label, _) = chip_of(window, "acme/widget#2").unwrap();
        assert_eq!(label, "acme/widget#2, Open, Change 2", "what the engine knows of it");
        assert!(
            chip_of(window, "acme/widget#5").is_none(),
            "an item nobody knows stays text"
        );
    })
    .unwrap();

    // The source says 2 is merged, and 5 arrives: the conversation follows, without reading it again.
    let mut merged = entry(2, Reason::Author);
    merged.item.state = ItemState::Merged;
    merged.item.updated_at = Timestamp(merged.item.updated_at.0 + 100);
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), merged, entry(5, Reason::Mention)];
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.sync_once()).unwrap();
    wait_until(cx, window, |window, _| {
        chip_of(window, "acme/widget#2").is_some_and(|(label, _)| label == "acme/widget#2, Merged, Change 2")
            && chip_of(window, "acme/widget#5").is_some()
    });

    // A right click gives the inbox row's menu: Mark done goes through the engine.
    cx.update_window(window, |_, window, cx| {
        let (_, chip) = chip_of(window, "acme/widget#2").unwrap();
        window.right_click(chip, cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        open_menu(window).iter().any(|item| item == "Mark done")
    });
    cx.update_window(window, |_, window, cx| {
        // Merged: not for the user, in Done but not marked done; it may move to either group.
        assert_eq!(
            open_menu(window),
            [
                "Open",
                "Open in the browser",
                "Copy link",
                "Link to this session",
                "Move to Needs me",
                "Move to Later",
                "Mark done"
            ]
        );
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some("Mark done"))
            .unwrap();
        window.click(item.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| open_menu(window).is_empty());
    wait_until(cx, window, |_, _| fake.done.lock().unwrap().contains(&key(2)));
    // A menu is made when it opens: wait until the window knows the item is done (the inbox and
    // the conversation's items change in the same batch), or it may still offer "Mark done".
    wait_until(cx, window, |_, cx| {
        let inbox = workspace.read(cx).inbox(cx).unwrap().read(cx).live_query().read(cx);
        inbox.rows().iter().any(|row| row.key == key(2) && row.done)
    });

    // The keyboard: Shift+F10 on the chip gives the same menu, now saying it is done; Enter opens
    // the item in its tab.
    let chip = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            chip_of(window, "acme/widget#2").unwrap().1
        })
        .unwrap();
    tab_to(cx, window, &chip);
    cx.simulate_keystrokes(window, "shift-f10");
    wait_until(cx, window, |window, _| {
        open_menu(window).iter().any(|item| item == "Mark not done")
    });
    close_menu(cx, window);
    tab_to(cx, window, &chip);
    press(cx, window, "enter");
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#2".to_owned(), true)));
}

#[gpui_kit::test]
fn the_composer_suggests_the_items_gargouille_knows_after_an_at(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut ticket = entry(3, Reason::Mention);
    ticket.item.title = "Something else".into();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author), ticket];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);

    write_in_composer(cx, window, &workspace, session, "about @change");
    let suggested = |window: &Window| -> Vec<String> {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .filter_map(|option| option.label().map(str::to_owned))
            .filter(|label| label.starts_with("acme/widget#"))
            .collect()
    };
    wait_until(cx, window, |window, _| !suggested(window).is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            suggested(window),
            ["acme/widget#1, Open, Change 1", "acme/widget#2, Open, Change 2"],
            "the items whose title matches, as the inbox orders them"
        );
    })
    .unwrap();
    // Enter puts the first in the message, as itself.
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    let written = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let panel = shell.session_panel(session).unwrap().read(cx);
        panel.composer().read(cx).input().read(cx).value().to_string()
    });
    assert!(written.contains("acme/widget#1"), "{written}");
}

#[gpui_kit::test]
fn texts_are_marked_again_when_a_project_or_a_connection_is_added(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let setup = setup(&dir, &fake, SOURCES);
    let sources = setup.sources.clone();
    let (window, workspace) = open_workspace(cx, setup);
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let revision = |cx: &mut TestAppContext| cx.update(|cx| gargouille_ui::live::references_revision(cx));
    cx.run_until_parked();
    let first = revision(cx);

    // Marking an item done changes nothing a text names.
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.mark_done(key(1), gargouille_engine::Origin::Click)).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(row_id(1))
            .is_none_or(|row| row.path().contains(&group("done")))
    });
    cx.run_until_parked();
    assert_eq!(revision(cx), first, "nothing to mark again");

    // An item of another repository: a project texts are read against.
    let mut other = entry(9, Reason::Mention);
    other.item.key = ItemKey::change("fake", "example.com", "acme/gadget", 9);
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), other];
    futures::executor::block_on(engine.sync_once()).unwrap();
    wait_until(cx, window, |_, cx| {
        gargouille_ui::live::references_revision(cx) != first
    });
    let second = revision(cx);

    // A connection added: the engine starts again, on a resolver of its own.
    std::fs::write(
        &sources,
        format!("{SOURCES}\n[[connection]]\nid = \"other\"\nkind = \"fake\"\nurl = \"https://example.org\"\nauth = \"none\"\n"),
    )
    .unwrap();
    let before = engine_of(cx, &workspace);
    workspace.update(cx, |workspace, cx| workspace.restart(cx));
    assert_ne!(engine_of(cx, &workspace), before, "restarted");
    let third = revision(cx);
    assert_ne!(third, second, "texts are marked again with the new connection");
    assert_ne!(third, first);
}

#[gpui_kit::test]
fn a_pull_request_is_written_as_its_kind_writes_it_in_the_inbox_and_the_composer(cx: &mut TestAppContext) {
    // The fake kind writes its items the default way, as GitHub does: `owner/repo#12` for a pull
    // request too.
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(7, Reason::ReviewRequested)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(7)).is_some());
    cx.update_window(window, |_, window, _| {
        // Where it is: in the row's name (and its title's tooltip), why it is here drawn instead.
        let said = window.find(row_id(7)).label().unwrap_or_default().to_owned();
        assert!(said.contains(", acme/widget#7,"), "the row says where it is: {said}");
        assert!(!said.contains("acme/widget!7"), "{said}");
    })
    .unwrap();

    let session = start_in_folder(cx, window, &workspace, &dir.0);
    write_in_composer(cx, window, &workspace, session, "about @widget#7");
    let suggested = |window: &Window| -> Vec<String> {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .filter_map(|option| option.label().map(str::to_owned))
            .filter(|label| label.ends_with("Change 7"))
            .collect()
    };
    wait_until(cx, window, |window, _| !suggested(window).is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(suggested(window), ["acme/widget#7, Open, Change 7"]);
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    let written = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let panel = shell.session_panel(session).unwrap().read(cx);
        panel.composer().read(cx).input().read(cx).value().to_string()
    });
    assert!(written.contains("acme/widget#7"), "{written}");
    assert!(!written.contains('!'), "{written}");
}
