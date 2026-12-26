//! The Inbox place: its groups and their counts, its search, its rows moved by hand and by the engine.

use std::sync::Arc;
use std::time::Duration;

use gargouille::state::{LiveQuery, Row};
use gargouille_model::{Care, ItemState, ItemType, Reason};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Pixels, Role, TestAppContext, Window};

use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, child, child_of, click, engine, entry, focused, group, groups, inbox_rows, key,
    open, open_workspace, palette_find, palette_keys, palette_rows, press, row_id, said_label, settings_title, setup,
    tab_to, tab_to_field, tabs, toggle_group, type_in, wait_until, write_agents,
};

fn group_of(cx: &mut TestAppContext, window: AnyWindowHandle, number: u64) -> Option<&'static str> {
    groups(cx, window)
        .into_iter()
        .zip(["needs-me", "later", "done"])
        .find(|((_, _, _, rows), _)| rows.contains(&number))
        .map(|(_, name)| name)
}

#[gpui_kit::test]
fn the_inbox_groups_items_by_care_with_their_counts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Author),
        entry(3, Reason::Mention),
        entry(4, Reason::Subscribed),
        entry(5, Reason::Watching),
        entry(6, Reason::ReviewRequested),
    ];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(6)).is_some());
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.mark_done(key(6), gargouille_engine::Origin::Click)).unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(6)).is_none());

    // Newest first in each group; done (and what is not for the user) folded away.
    assert_eq!(
        groups(cx, window),
        [
            ("Needs me".to_owned(), true, "2".to_owned(), vec![3, 1]),
            ("Later".to_owned(), true, "2".to_owned(), vec![5, 2]),
            ("Done".to_owned(), false, "2".to_owned(), vec![]),
        ]
    );
    cx.update_window(window, |_, window, _| {
        let list = window.find("inbox-rows");
        assert_eq!(list.role(), Some(Role::ListBox));
        assert_eq!(list.label(), Some("Items"));
        assert_eq!(
            window.find(row_id(3)).label(),
            Some("Change 3, Open, mentioned, someone, acme/widget#3, 1970-01-01 00:00 UTC"),
            "its state, why it is here, who wrote it, where it is and when it changed"
        );
        assert_eq!(
            gpui_kit::base::test_support::texts(window)
                .iter()
                .find(|text| text.path().contains(&child("inbox-header", "count")))
                .map(|text| text.text().to_owned())
                .as_deref(),
            Some("4"),
            "the place counts what is not done"
        );
    })
    .unwrap();

    toggle_group(cx, window, "done");
    assert_eq!(
        groups(cx, window)[2],
        ("Done".to_owned(), true, "2".to_owned(), vec![6, 4])
    );
}

#[gpui_kit::test]
fn the_inbox_is_searched_with_free_text_and_qualifiers(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut cache = entry(1, Reason::ReviewRequested);
    cache.item.title = "Add a cache in front of the reader".into();
    cache.item.author = Some("ada".into());
    let mut crash = entry(2, Reason::Assigned);
    crash.item.title = "Crash on start".into();
    crash.item.item_type = ItemType::Issue;
    let mut draft = entry(3, Reason::Author);
    draft.item.state = ItemState::Draft;
    *fake.entries.lock().unwrap() = vec![cache, crash, draft];
    let (window, _workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    let all = inbox_rows(cx, window);
    assert_eq!(all.len(), 3);

    click(cx, window, "inbox-filter");
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("inbox-search-input").is_some(), "the field opens");
        assert_eq!(said_label(window, "inbox-search-count").as_deref(), Some("3"));
    })
    .unwrap();

    type_in(cx, window, "inbox-search-input", "cache");
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_none());
    assert_eq!(inbox_rows(cx, window), [1], "free text: the title");
    cx.update_window(window, |_, window, _| {
        assert_eq!(said_label(window, "inbox-search-count").as_deref(), Some("1"));
        assert_eq!(
            said_label(window, child("inbox-header", "count")).as_deref(),
            Some("3"),
            "the place still counts the whole inbox"
        );
    })
    .unwrap();

    let search = |cx: &mut TestAppContext, said: &str| {
        cx.update_window(window, |_, window, cx| {
            window.click("inbox-search-input", cx);
            window.press(&format!("{SECONDARY}-a"), cx);
            window.press("backspace", cx);
            window.input(said, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    search(cx, "is:issue");
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_none());
    assert_eq!(inbox_rows(cx, window), [2]);
    search(cx, "-is:draft author:ada");
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_none());
    assert_eq!(inbox_rows(cx, window), [1]);
    search(cx, "reason:author from:inbox");
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_none());
    assert_eq!(inbox_rows(cx, window), [3]);

    search(cx, "nothing-like-it");
    wait_until(cx, window, |window, _| window.try_find("inbox-no-match").is_some());

    // Cleared, the whole inbox again; closed, the field goes.
    search(cx, "");
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    assert_eq!(inbox_rows(cx, window), all);
    search(cx, "crash");
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_none());
    click(cx, window, "inbox-filter");
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("inbox-search-input").is_none(), "closed");
    })
    .unwrap();
    assert_eq!(inbox_rows(cx, window), all);
}

/// What the inbox's search field says, when it is open.
fn inbox_search_value(window: &Window) -> Option<String> {
    window
        .try_find("inbox-search-input")
        .and_then(|field| field.value().map(str::to_owned))
}

/// Ctrl+F (Cmd+F on macOS) puts the focus in the inbox's search, opened if it was not, its text
/// selected: from its list, from its own field, from the main window while the inbox is shown
/// (#809). Elsewhere it is left to what has the focus.
#[gpui_kit::test]
fn ctrl_f_puts_the_focus_in_the_inbox_search_its_text_selected(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention), entry(2, Reason::Mention)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let search: gpui_kit::ElementId = "inbox-search-input".into();

    // From the list: the field opens, focused.
    tab_to(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.run_until_parked();
    assert!(focused(cx, window, &search), "the field opens with the focus");
    cx.simulate_input(window, "change");
    cx.run_until_parked();

    // Back in the list, then again: the text is selected, what is typed replaces it.
    tab_to(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.run_until_parked();
    assert!(focused(cx, window, &search));
    cx.simulate_input(window, "two");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            inbox_search_value(window).as_deref(),
            Some("two"),
            "the text was selected"
        );
    })
    .unwrap();

    // In the field itself: selected again.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.simulate_input(window, "one");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(inbox_search_value(window).as_deref(), Some("one"));
    })
    .unwrap();

    // From an item's tab while the inbox is shown: the search emptied first, every row listed.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f backspace"));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    tab_to(cx, window, &"item-done".into());
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.run_until_parked();
    assert!(focused(cx, window, &search), "from the main window, the inbox shown");
    // From the field where the item's conversation starts, too.
    tab_to_field(cx, window, "start-composer");
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.run_until_parked();
    assert!(focused(cx, window, &search), "from a composer");

    // The side panel collapsed: shown again, the field focused, its text selected.
    cx.simulate_input(window, "change");
    tab_to(cx, window, &"item-done".into());
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-b"));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inbox-panel").is_none(), "collapsed");
    })
    .unwrap();
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.run_until_parked();
    assert!(focused(cx, window, &search), "the panel shown, the field focused");
    cx.simulate_input(window, "two");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            inbox_search_value(window).as_deref(),
            Some("two"),
            "the text was selected"
        );
    })
    .unwrap();

    // Another place shown: the keys are left where the focus is.
    click(cx, window, "place-agents");
    let rail: gpui_kit::ElementId = "place-agents".into();
    tab_to(cx, window, &rail);
    let searching = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            workspace
                .read(cx)
                .shell()
                .unwrap()
                .read(cx)
                .inbox()
                .read(cx)
                .is_searching()
        })
    };
    let was_searching = searching(cx);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-f"));
    cx.run_until_parked();
    let place = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).place());
    assert_eq!(place, gargouille::shell::Place::Agents, "it stays where it is");
    assert!(focused(cx, window, &rail), "the focus stays where it was");
    assert_eq!(searching(cx), was_searching, "the inbox's search is left as it was");
}

/// The palette lists "Search the inbox" with its keys while the inbox is shown; chosen, it does
/// what they do (#809).
#[gpui_kit::test]
fn the_palette_lists_searching_the_inbox_with_its_keys(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());

    palette_find(cx, window, "search the inbox");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(palette_rows(window, "commands"), ["Search the inbox"]);
        let keys = palette_keys(window, "commands");
        assert!(
            keys[0].as_deref().is_some_and(|keys| keys.ends_with('F')),
            "with its keys: {keys:?}"
        );
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(
        focused(cx, window, &"inbox-search-input".into()),
        "chosen, the search has the focus"
    );

    cx.simulate_keystrokes(window, "escape");
    click(cx, window, "place-agents");
    palette_find(cx, window, "search the inbox");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            palette_rows(window, "commands").is_empty(),
            "the inbox not shown: not listed"
        );
    })
    .unwrap();
}

/// The width of the focus ring gpui-component draws outside a control's border
/// (`gpui_component::styled::FOCUS_RING_WIDTH`, crate-private): an ancestor that clips its content
/// cuts it unless the control leaves it this much room.
fn focus_ring_width() -> Pixels {
    Pixels::from(3.0)
}

/// The search field sits in its panel's scrolling content, which cuts what passes its edges: the
/// field leaves its focus ring room on the top and the sides, whole under the panel's header
/// (#584). Its search landmark is named after what it searches.
#[gpui_kit::test]
fn the_inbox_search_field_has_room_for_its_focus_ring(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    // Without the notice under the header, the content starts where the header ends.
    click(cx, window, "inbox-rules-only-close");
    click(cx, window, "inbox-filter");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inbox-rules-only").is_none(), "no notice");
        let search = window.find("inbox-search");
        assert_eq!(search.role(), Some(Role::Search), "a search landmark");
        assert_eq!(search.label(), Some("Search the inbox"));
        let content_top = window.find("inbox-header").bounds().bottom();
        let panel = window.find("inbox-panel").bounds();
        let field = window.find("inbox-search-input").bounds();
        assert!(
            field.top() - focus_ring_width() >= content_top,
            "the ring's top shows: the field at {:?}, the content from {:?}",
            field.top(),
            content_top
        );
        assert!(
            field.left() - focus_ring_width() >= panel.left() && field.right() + focus_ring_width() <= panel.right(),
            "the ring's sides show: the field {field:?} in the panel {panel:?}"
        );
    })
    .unwrap();
}

/// A search follows the engine, as the inbox does.
#[gpui_kit::test]
fn the_inbox_searched_follows_the_engine(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    click(cx, window, "inbox-filter");
    type_in(cx, window, "inbox-search-input", "-is:done");
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.mark_done(key(1), gargouille_engine::Origin::Click)).unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_none());
    assert_eq!(inbox_rows(cx, window), [2]);
}

#[gpui_kit::test]
fn a_change_from_the_engine_moves_a_row_between_groups(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let inbox: gpui_kit::Entity<LiveQuery> =
        cx.update(|cx| workspace.read(cx).inbox(cx).unwrap().read(cx).live_query().clone());
    toggle_group(cx, window, "done");
    assert_eq!(group_of(cx, window, 1), Some("needs-me"));

    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.mark_done(key(1), gargouille_engine::Origin::Click)).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(row_id(1))
            .is_some_and(|row| row.path().contains(&group("done")))
    });
    let drawn = groups(cx, window);
    assert_eq!(
        (drawn[0].2.as_str(), drawn[2].2.as_str()),
        ("0", "1"),
        "the counts follow"
    );

    futures::executor::block_on(engine.reopen(key(1))).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(row_id(1))
            .is_some_and(|row| row.path().contains(&group("needs-me")))
    });
    futures::executor::block_on(engine.set_care(key(2), Some(Care::NeedsMe))).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(row_id(2))
            .is_some_and(|row| row.path().contains(&group("needs-me")))
    });
    assert_eq!(groups(cx, window)[0].3, [2, 1]);
    let same = cx.update(|cx| workspace.read(cx).inbox(cx).unwrap().read(cx).live_query() == &inbox);
    assert!(same, "the same list, kept current: nothing reloaded");
}

#[gpui_kit::test]
fn a_group_folds_and_opens(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());

    toggle_group(cx, window, "needs-me");
    let drawn = groups(cx, window);
    assert_eq!(
        drawn[0],
        ("Needs me".to_owned(), false, "1".to_owned(), vec![]),
        "folded, still counted"
    );
    assert_eq!(drawn[1].3, [2], "the other groups stay");

    // The keyboard opens it again: its title is a disclosure.
    tab_to(cx, window, &child_of("inbox-group-needs-me", "header"));
    press(cx, window, "enter");
    assert_eq!(groups(cx, window)[0].3, [1]);
}

#[gpui_kit::test]
fn an_empty_inbox_says_so(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("inbox-loading").is_none(), "read: not loading");
        assert!(window.try_find("inbox-rows").is_none(), "no groups");
        let empty = window.find("inbox-empty");
        assert_eq!(empty.role(), Some(Role::Status));
        assert_eq!(empty.label(), Some("Nothing here"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn done_in_the_item_panel_leaves_the_inbox_in_the_same_frame(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());

    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(row_id(1)).selected(), Some(true));
    })
    .unwrap();
    // The details come from the source, through the bridge.
    wait_until(cx, window, |window, _| window.try_find_by_label("Facts").is_some());

    cx.update_window(window, |_, window, cx| window.click("item-done", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_none());
    cx.update_window(window, |_, window, _| {
        // The frame the row left is the frame the panel says it is done: one update for both.
        assert_eq!(window.find("item-done").label(), Some("Not done"));
        assert!(window.try_find(row_id(3)).is_some(), "the other item stays");
    })
    .unwrap();
    wait_until(cx, window, |_, _| fake.done.lock().unwrap().contains(&key(1)));
}

#[gpui_kit::test]
fn the_keyboard_moves_through_the_groups_and_opens_what_it_is_on(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Author),
        entry(3, Reason::Mention),
    ];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());

    // Tab reaches the list: one tab stop, its rows are not.
    tab_to(cx, window, &"inbox-rows".into());
    let selected = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find_all_by_role(Role::ListBoxOption)
                    .iter()
                    .all(|row| row.focused() != Some(true)),
                "the list keeps the focus"
            );
            [1, 2, 3]
                .into_iter()
                .filter(|&number| window.try_find(row_id(number)).and_then(|row| row.selected()) == Some(true))
                .collect::<Vec<_>>()
        })
        .unwrap()
    };
    assert_eq!(selected(cx), Vec::<u64>::new(), "nothing selected yet");

    cx.simulate_keystrokes(window, "down");
    assert_eq!(selected(cx), [3], "Down selects the first row");
    assert_eq!(tabs(cx, window), [("acme/widget#3".to_owned(), true)], "and opens it");
    cx.simulate_keystrokes(window, "down down");
    assert_eq!(selected(cx), [2], "from one group to the next");
    cx.simulate_keystrokes(window, "home");
    assert_eq!(selected(cx), [3], "Home goes back to the first");
    cx.simulate_keystrokes(window, "end");
    assert_eq!(selected(cx), [2], "End to the last");

    // Closing the tabs leaves nothing selected: the list follows the active tab. Down opens the
    // first row again; Enter opens the row it is on, in its tab, not another.
    for _ in 0..3 {
        cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    }
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    tab_to(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, "down");
    cx.simulate_keystrokes(window, "enter");
    assert_eq!(tabs(cx, window), [("acme/widget#3".to_owned(), true)], "Enter opens it");

    // Shift+F10 opens its menu, as a right click: Mark done moves it to Done, through the engine.
    cx.simulate_keystrokes(window, "shift-f10");
    wait_until(cx, window, |window, _| window.try_find_by_label("Mark done").is_some());
    cx.update_window(window, |_, window, cx| {
        let id = window.find_by_label("Mark done").path().last().unwrap().clone();
        window.click(id, cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_none());
    assert_eq!(groups(cx, window)[2].2, "1");
    wait_until(cx, window, |_, _| fake.done.lock().unwrap().contains(&key(3)));

    // A folded group's rows are passed by.
    toggle_group(cx, window, "needs-me");
    tab_to_itself(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, "home");
    assert_eq!(selected(cx), [2], "Home goes to the first open group's first row");
}

/// The row menu moves an item between Needs me, Later and Done, and so do keys on the row
/// selected (N, L, D); a move shows in the list and in the item's tab in the same frame.
#[gpui_kit::test]
fn an_item_moves_between_needs_me_later_and_done_from_its_menu_and_keys(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    toggle_group(cx, window, "done");
    let in_group = |number: u64, name: &'static str| {
        move |window: &mut Window, _: &mut App| {
            window
                .try_find(row_id(number))
                .is_some_and(|row| row.path().contains(&group(name)))
        }
    };

    // Down selects the first row (Needs me) and opens it; its menu offers the other groups.
    tab_to_itself(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, "down");
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    cx.simulate_keystrokes(window, "shift-f10");
    let mut items = Vec::new();
    wait_until(cx, window, |window, _| {
        items = window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect();
        !items.is_empty()
    });
    assert_eq!(
        items,
        ["Open", "Open in the browser", "Copy link", "Move to Later", "Mark done"]
    );
    cx.update_window(window, |_, window, cx| {
        let id = window.find_by_label("Move to Later").path().last().unwrap().clone();
        window.click(id, cx);
    })
    .unwrap();
    wait_until(cx, window, in_group(1, "later"));
    assert_eq!(groups(cx, window)[1].3, [2, 1], "newest first in its new group");

    // The keys act on the row selected, which follows it.
    tab_to(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, "n");
    wait_until(cx, window, in_group(1, "needs-me"));
    cx.simulate_keystrokes(window, "d");
    wait_until(cx, window, in_group(1, "done"));
    cx.update_window(window, |_, window, _| {
        // The frame the row moved is the frame its tab says it is done.
        assert_eq!(window.find("item-done").label(), Some("Not done"));
        assert_eq!(window.find(row_id(1)).selected(), Some(true), "still selected");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "l");
    wait_until(cx, window, in_group(1, "later"));
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-done").label(), Some("Done"), "out of done");
    })
    .unwrap();
    // D on what is done takes it out of done, back where it was put.
    cx.simulate_keystrokes(window, "d");
    wait_until(cx, window, in_group(1, "done"));
    cx.simulate_keystrokes(window, "d");
    wait_until(cx, window, in_group(1, "later"));
    wait_until(cx, window, |_, _| fake.done.lock().unwrap().contains(&key(1)));
}

/// A key moving a row to the group it is in already changes nothing: no verdict of the user is
/// recorded, and the rules still decide when its feed says more.
#[gpui_kit::test]
fn a_key_moving_a_row_where_it_is_records_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(2, Reason::Author)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    assert_eq!(group_of(cx, window, 2), Some("later"));
    tab_to(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, "down");
    cx.simulate_keystrokes(window, "l");
    cx.run_until_parked();

    // Same version, now a review is asked: the rules put it in Needs me.
    *fake.entries.lock().unwrap() = vec![entry(2, Reason::ReviewRequested)];
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.sync_once()).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(row_id(2))
            .is_some_and(|row| row.path().contains(&group("needs-me")))
    });
}

#[gpui_kit::test]
fn ten_thousand_rows_draw_only_those_in_view_a_page_at_a_time(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    // No connection: nothing is ever read again, so no read of the store replaces the rows set
    // here (#399). The inbox's first read is waited for: it would too.
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, "version = 1\n"));
    wait_until(cx, window, |window, cx| {
        window.try_find("inbox-no-connections").is_some()
            && workspace
                .read(cx)
                .inbox(cx)
                .is_some_and(|inbox| inbox.read(cx).live_query().read(cx).loaded())
    });

    let rows: Vec<Row> = (0..10_000)
        .map(|number| Row {
            key: key(number),
            title: format!("Change {number}").into(),
            item_type: ItemType::PullRequest,
            state: ItemState::Open,
            care: Care::NeedsMe,
            reference: format!("acme/widget#{number}").into(),
            reason: Some(("review requested".into(), gargouille_ui::Tone::Info)),
            author: Some("someone".into()),
            author_picture: None,
            brief: None,
            time: ("2h".into(), "2026-12-11 10:00 UTC".into()),
            group: None,
            moved: false,
            done: false,
            url: None,
        })
        .collect();
    let inbox: gpui_kit::Entity<LiveQuery> =
        cx.update(|cx| workspace.read(cx).inbox(cx).unwrap().read(cx).live_query().clone());
    cx.update(|cx| inbox.update(cx, |inbox, cx| inbox.set(rows, cx)));

    let started = std::time::Instant::now();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // A page of 100 rows, of which the list draws only those in view.
        let drawn = window.find_all_by_role(Role::ListBoxOption).len();
        assert!(drawn > 0 && drawn < 100, "{drawn} rows drawn for 10 000");
        assert_eq!(window.find("inbox-group-needs-me-more").label(), Some("Show 100 more"));
    })
    .unwrap();
    // A generous bound for debug builds on CI; the frame budget is checked in release by hand.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a frame took {:?}",
        started.elapsed()
    );

    // The next page, on demand.
    cx.update_window(window, |_, window, cx| window.click("inbox-group-needs-me-more", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("inbox-group-needs-me-more").label(), Some("Show 100 more"));
        let drawn = window.find_all_by_role(Role::ListBoxOption).len();
        assert!(drawn > 0 && drawn < 100, "{drawn} rows drawn of the 200 shown");
    })
    .unwrap();
}

/// A long first read shows as it goes (#260): its rows appear before it ends, and the status
/// bar says how far it is.
#[gpui_kit::test]
fn rows_appear_before_a_long_read_ends(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention), entry(2, Reason::Mention)];
    let (release, held) = futures::channel::oneshot::channel();
    *fake.held.lock().unwrap() = Some(held);
    let window = open(cx, setup(&dir, &fake, SOURCES));

    let sync_line = |window: &Window| {
        window
            .try_find("status-sync")
            .and_then(|line| line.value().map(str::to_owned))
    };
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find(row_id(2)).is_some()
    });
    wait_until(cx, window, |window, _| {
        sync_line(window).as_deref() == Some("inbox: 0 of 2")
    });

    release.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        sync_line(window).as_deref() == Some("Read just now")
    });
}

#[gpui_kit::test]
fn an_empty_inbox_offers_to_add_a_connection(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_workspace(cx, setup(&dir, &fake, "version = 1\n"));
    wait_until(cx, window, |window, _| {
        window.try_find("inbox-add-connection").is_some()
    });
    click(cx, window, "inbox-add-connection");
    wait_until(cx, window, |window, _| window.try_find("add-url-input").is_some());
    assert_eq!(
        settings_title(cx, window).as_deref(),
        Some("Connections"),
        "the settings under it"
    );
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("connections-none").is_some());
    })
    .unwrap();
    assert!(
        focused(cx, window, &"add-url-input".into()),
        "the first field to type in has the focus"
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("add-url-input").is_none());
}

/// Presses Tab until `id` itself has the focus, not a control in it: a list, from one of its
/// groups' titles (a click on a title leaves the focus there).
#[track_caller]
fn tab_to_itself(cx: &mut TestAppContext, window: AnyWindowHandle, id: &gpui_kit::ElementId) {
    let itself = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            // What holds the focus is the innermost element said focused (those around it are
            // too).
            window
                .elements()
                .iter()
                .filter(|element| element.focused() == Some(true))
                .max_by_key(|element| element.path().len())
                .is_some_and(|element| element.path().last() == Some(id))
        })
        .unwrap()
    };
    for _ in 0..80 {
        if itself(cx) {
            return;
        }
        cx.update_window(window, |_, window, cx| window.focus_next(cx)).unwrap();
        cx.run_until_parked();
    }
    panic!("Tab never reached {id:?} itself");
}
