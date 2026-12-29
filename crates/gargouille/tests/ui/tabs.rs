//! The open tabs: opened, closed, named; come back after a restart (#1023).

use std::sync::Arc;

use gargouille::{CloseTab, NextTab};
use gargouille_engine::ViewId;
use gargouille_model::Reason;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use crate::support::{
    Fake, SECONDARY, SOURCES, SOURCES_WITH_BOARD, TempDir, add_public_connection, check_menu, child, choose, click,
    close_settings, engine, engine_of, entries, entry, field_focused, field_value, focused, inbox_of_three, key,
    let_it_save, margin, menu_entries, menu_items, open, open_connection, open_draft, open_workspace, review_changes,
    row_id, send, setup, shown, start_again, start_in_folder, state_label, subagents_of, tab_to, tabs, tabs_now,
    ui_state_file, view_card, views_fake, wait_until, with_shell, write_agents, write_in_composer,
};

#[gpui_kit::test]
fn an_item_opens_in_one_tab_and_its_tab_closes(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find(row_id(3)).is_some()
    });
    let (one, three) = ("acme/widget#1".to_owned(), "acme/widget#3".to_owned());

    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    assert_eq!(tabs(cx, window), [(one.clone(), true)]);
    cx.update_window(window, |_, window, cx| window.click(row_id(3), cx))
        .unwrap();
    assert_eq!(tabs(cx, window), [(one.clone(), false), (three.clone(), true)]);
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    assert_eq!(
        tabs(cx, window),
        [(one.clone(), true), (three.clone(), false)],
        "opened again: its tab, not another"
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("tabs-close-0").label(), Some("Close acme/widget#1"));
        assert_eq!(window.find(margin()).label(), Some("Linked to acme/widget#1"));
        assert!(
            window.try_find(child("linked", "header")).is_none(),
            "it links nothing: the margin starts with the item"
        );
    })
    .unwrap();

    // A click on the active tab's close button: the next one becomes active.
    cx.update_window(window, |_, window, cx| window.click("tabs-close-0", cx))
        .unwrap();
    assert_eq!(tabs(cx, window), [(three.clone(), true)]);
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(row_id(3)).selected(),
            Some(true),
            "the list follows the tab"
        );
    })
    .unwrap();

    // The keyboard closes the active tab.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("center-none").is_some(), "nothing open");
        assert!(window.try_find("tabs").is_none(), "nor a tab bar");
    })
    .unwrap();
    let bound = cx.update(|cx| {
        cx.key_bindings()
            .borrow()
            .bindings_for_action(&CloseTab)
            .next()
            .is_some()
            && cx
                .key_bindings()
                .borrow()
                .bindings_for_action(&NextTab)
                .next()
                .is_some()
    });
    assert!(bound, "closing and moving through tabs have shortcuts");
}

/// A tab's menu (a right click, or Shift+F10 on the focused tab) closes it, the others, those to
/// its right or all of them, as its close button does; an entry with no tab to close is disabled.
#[gpui_kit::test]
fn a_tabs_menu_closes_it_the_others_those_to_its_right_or_all(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=4).map(|number| entry(number, Reason::Mention)).collect();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(4)).is_some());
    for number in 1..=4 {
        click(cx, window, row_id(number));
    }
    let name = |number: u64| format!("acme/widget#{number}");
    let all = |cx: &mut TestAppContext| {
        entries(&[
            ("Close", true),
            ("Close other tabs", true),
            ("Close tabs to the right", true),
            ("Close all tabs", true),
        ]) == check_menu(cx, window, "tabs-tab-1")
    };

    // The last tab has none to its right.
    assert_eq!(
        check_menu(cx, window, "tabs-tab-3"),
        entries(&[
            ("Close", true),
            ("Close other tabs", true),
            ("Close tabs to the right", false),
            ("Close all tabs", true),
        ])
    );
    assert!(all(cx), "a tab in the middle can close either side");

    // Closing those to the right of the second closes the active one: the second becomes active,
    // and the list follows it.
    choose(cx, window, "Close tabs to the right");
    assert_eq!(tabs(cx, window), [(name(1), false), (name(2), true)]);
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(row_id(2)).selected(),
            Some(true),
            "the list follows the tab"
        );
    })
    .unwrap();

    // The keyboard: Shift+F10 on the focused tab gives the same menu; those to its right close,
    // and the focus stays on it.
    click(cx, window, row_id(3));
    click(cx, window, row_id(4));
    click(cx, window, "tabs-tab-1");
    assert_eq!(
        tabs(cx, window),
        [(name(1), false), (name(2), true), (name(3), false), (name(4), false)]
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    tab_to(cx, window, &"tabs-tab-1".into());
    cx.simulate_keystrokes(window, "shift-f10");
    wait_until(cx, window, |window, _| !menu_entries(window).is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            menu_entries(window),
            entries(&[
                ("Close", true),
                ("Close other tabs", true),
                ("Close tabs to the right", true),
                ("Close all tabs", true),
            ])
        );
    })
    .unwrap();
    choose(cx, window, "Close tabs to the right");
    assert_eq!(tabs(cx, window), [(name(1), false), (name(2), true)]);
    assert!(
        focused(cx, window, &"tabs-tab-1".into()),
        "the focus stays on the tab its menu was opened on"
    );

    // The others close.
    assert_eq!(
        check_menu(cx, window, "tabs-tab-1"),
        entries(&[
            ("Close", true),
            ("Close other tabs", true),
            ("Close tabs to the right", false),
            ("Close all tabs", true),
        ])
    );
    choose(cx, window, "Close other tabs");
    assert_eq!(tabs(cx, window), [(name(2), true)]);

    // Alone, it has no other tab to close; Close closes it.
    assert_eq!(
        check_menu(cx, window, "tabs-tab-0"),
        entries(&[
            ("Close", true),
            ("Close other tabs", false),
            ("Close tabs to the right", false),
            ("Close all tabs", true),
        ])
    );
    choose(cx, window, "Close");
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("center-none").is_some(), "nothing open");
    })
    .unwrap();
}

/// "Close all tabs", from any tab's menu, closes every tab as its close button does: nothing is
/// open then, and the list selects nothing. From the keyboard, the empty centre's action takes
/// the focus the bar had, with its ring (#625).
#[gpui_kit::test]
fn a_tabs_menu_closes_every_tab(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=3).map(|number| entry(number, Reason::Mention)).collect();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    for number in 1..=3 {
        click(cx, window, row_id(number));
    }
    assert_eq!(tabs(cx, window).len(), 3);

    // From a tab that is not the active one.
    check_menu(cx, window, "tabs-tab-0");
    choose(cx, window, "Close all tabs");
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("center-none").is_some(), "nothing open");
        assert!(window.try_find("tabs").is_none(), "nor a tab bar");
        for number in 1..=3 {
            assert_ne!(
                window.find(row_id(number)).selected(),
                Some(true),
                "the list follows: nothing selected"
            );
        }
    })
    .unwrap();

    // The keyboard: Shift+F10 on the focused tab (the active one), "Close all tabs" chosen with
    // the keys (past "Close tabs to the right", disabled on the last tab).
    for number in 1..=2 {
        click(cx, window, row_id(number));
    }
    tab_to(cx, window, &"tabs-tab-1".into());
    cx.simulate_keystrokes(window, "shift-f10");
    wait_until(cx, window, |window, _| !menu_entries(window).is_empty());
    cx.simulate_keystrokes(window, "down down down enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    assert!(
        focused(cx, window, &"center-none-start".into()),
        "the empty centre's action has the focus the bar had"
    );
    cx.update_window(window, |_, window, _| {
        assert!(window.last_input_was_keyboard(), "a close by keys: its ring shows");
    })
    .unwrap();
}

/// Ctrl+W on the last tab gives the focus the bar had to the empty centre's action; a focus
/// elsewhere, in the side panel's list, stays there (#625).
#[gpui_kit::test]
fn closing_the_last_tab_gives_the_focus_to_the_empty_centre(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(row_id(1)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });

    // From the tab bar.
    click(cx, window, row_id(1));
    tab_to(cx, window, &"tabs-tab-0".into());
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    assert!(
        focused(cx, window, &"center-none-start".into()),
        "the empty centre's action has the focus the bar had"
    );

    // Enter on it starts a draft, its field focused.
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert!(
        field_focused(cx, window, "draft-composer"),
        "the action starts a session"
    );

    // The draft's × clicked: the focus goes to the action too, without its ring.
    click(cx, window, "tabs-close-0");
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    assert!(focused(cx, window, &"center-none-start".into()));
    cx.update_window(window, |_, window, _| {
        assert!(!window.last_input_was_keyboard(), "a close by the mouse: no ring");
    })
    .unwrap();

    // From the list, its row clicked: the focus stays in it.
    click(cx, window, row_id(1));
    assert!(focused(cx, window, &"inbox-rows".into()));
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    assert!(focused(cx, window, &"inbox-rows".into()), "the list keeps the focus");
    assert!(!focused(cx, window, &"center-none-start".into()));
}

/// A tab's menu acts on its tab, though another tab closed on its own while the menu was open
/// (a session deleted, a view gone): its entries say what they can close then, not when it opened.
#[gpui_kit::test]
fn a_tabs_menu_acts_on_its_tab_though_another_closed_while_it_was_open(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=4).map(|number| entry(number, Reason::Mention)).collect();
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(4)).is_some());
    for number in 1..=4 {
        click(cx, window, row_id(number));
    }
    let name = |number: u64| format!("acme/widget#{number}");

    // The menu of #3, then #1 closes under it: #3 is now the second tab.
    check_menu(cx, window, "tabs-tab-2");
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().cloned().unwrap();
        shell.update(cx, |shell, cx| shell.close(0, window, cx));
    })
    .unwrap();
    assert_eq!(tabs(cx, window), [(name(2), false), (name(3), false), (name(4), true)]);
    choose(cx, window, "Close tabs to the right");
    assert_eq!(
        tabs(cx, window),
        [(name(2), false), (name(3), true)],
        "#4 closed, to the right of #3"
    );
}

/// An item's tab opened with a session already about it reads the session's name in its first
/// frame, from the sessions list, not "Session N" until the session's own read lands (#948).
#[gpui_kit::test]
fn an_item_tab_opened_on_its_session_is_named_after_it_from_its_first_frame(cx: &mut TestAppContext) {
    let (dir, window, workspace) = inbox_of_three(cx);
    let engine = engine(cx, &workspace);
    let options = gargouille_model::agent::StartOptions {
        about: Some(gargouille_model::agent::SessionAbout::Item(key(1))),
        ..Default::default()
    };
    let session = futures::executor::block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap();
    futures::executor::block_on(engine.rename_session(session, Some("Cache the reader".into()))).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let list = shell.sessions().read(cx).list().read(cx);
        list.summary(session)
            .is_some_and(|summary| summary.shown_title() == Some("Cache the reader"))
    });

    // Opened and drawn in the same turn: nothing read since.
    let shell = cx.update(|cx| workspace.read(cx).shell().unwrap().clone());
    let named = cx
        .update_window(window, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.open_item(key(1), window, cx));
            window.render_frame(cx);
            window
                .try_find("tabs-tab-0")
                .and_then(|tab| tab.label().map(str::to_owned))
        })
        .unwrap();
    assert_eq!(named.as_deref(), Some("Cache the reader"), "from the first frame");
}

/// What the tabs say, in order, the active one marked with a `*`.
fn tabs_said(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    tabs(cx, window)
        .into_iter()
        .map(|(name, active)| if active { format!("*{name}") } else { name })
        .collect()
}

#[gpui_kit::test]
fn the_tabs_open_come_back_after_a_restart(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), views_fake());
    *fake.changes.lock().unwrap() = Some(review_changes());
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES_WITH_BOARD));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    futures::executor::block_on(engine(cx, &workspace).rename_session(session, Some("Cache the reader".into())))
        .unwrap();
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_item_tab(key(1), window, cx);
        shell.open_view(ViewId::Board("roadmap".into()), window, cx);
        shell.open_review(key(2), window, cx);
        shell.open_item_tab(key(4), window, cx);
        // In front, with a tab opened after it.
        shell.open_item_tab(key(1), window, cx);
    });
    let open = [
        "Cache the reader",
        "*acme/widget#1",
        "Roadmap",
        "Review · acme/widget#2",
        "acme/widget#4",
    ];
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    assert_eq!(tabs_said(cx, window), open);

    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES_WITH_BOARD));
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    let named = |window: &Window| {
        let tabs = window.find_all_by_role(Role::Tab);
        tabs.first().and_then(|tab| tab.label().map(str::to_owned)).as_deref() == Some("Cache the reader")
    };
    wait_until(cx, window, |window, _| named(window));
    assert_eq!(tabs_said(cx, window), open);

    // Each shows its page once selected, in its place.
    for (at, page) in [
        (0, gpui_kit::ElementId::from("session-panel")),
        (2, view_card(10)),
        (4, "item-done".into()),
    ] {
        with_shell(cx, window, &workspace, |shell, window, cx| {
            shell.activate(at, window, cx);
        });
        wait_until(cx, window, |window, _| window.try_find(page.clone()).is_some());
    }
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(3, window, cx);
    });
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        assert!(shell.review(&key(2)).is_some());
    });
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(4, window, cx);
    });
    let mut last = open.map(|name| name.trim_start_matches('*').to_owned()).to_vec();
    last[4].insert(0, '*');
    assert_eq!(tabs_said(cx, window), last, "none opened twice, none moved");
}

#[gpui_kit::test]
fn a_tab_that_came_back_reads_nothing_until_it_is_selected(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention), entry(3, Reason::Mention)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_item_tab(key(1), window, cx);
        shell.open_item_tab(key(3), window, cx);
    });
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());

    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.sessions().read(cx).list().read(cx).loaded()
    });
    let shell = cx.update(|cx| workspace.read(cx).shell().unwrap().clone());
    cx.update(|cx| {
        let shell = shell.read(cx);
        let bridge = shell.bridge().read(cx);
        assert!(bridge.item_model(&key(3)).is_some(), "the one in front is read");
        assert!(bridge.item_model(&key(1)).is_none(), "the other waits");
        assert!(shell.session_panel(session).is_none(), "so does the session");
    });

    // Its conversation shows, its agent not started: the user resumes it.
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.activate(0, window, cx);
    });
    wait_until(cx, window, |window, _| window.try_find("session-resume").is_some());
    assert_eq!(state_label(cx, window), "Detached");
}

#[gpui_kit::test]
fn a_tab_whose_session_view_or_connection_is_gone_does_not_come_back(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    std::fs::create_dir_all(dir.0.join("state")).unwrap();
    let kept = format!("[[tabs]]\nkind = \"item\"\nitem = \"{}\"\n", key(1));
    std::fs::write(
        ui_state_file(&dir),
        format!(
            "version = 1\n\
             [[tabs]]\nkind = \"session\"\nsession = 41\nactive = true\n\
             [[tabs]]\nkind = \"view\"\nview = 9\n\
             [[tabs]]\nkind = \"board\"\nfeed = \"gone\"\n\
             [[tabs]]\nkind = \"item\"\nitem = \"fake:gone.example.com/acme/widget!2\"\n\
             {kept}"
        ),
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.find_all_by_role(Role::Tab).len() == 1 && window.try_find("item-done").is_some()
    });
    assert_eq!(tabs_said(cx, window), ["*acme/widget#1"]);
    let_it_save(cx);
    assert_eq!(
        std::fs::read_to_string(ui_state_file(&dir)).unwrap(),
        format!("version = 1\n\n{kept}active = true\n"),
        "nor are they kept"
    );
}

#[gpui_kit::test]
fn a_draft_is_not_kept_and_leaves_the_front_to_its_neighbour(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    open_draft(cx, window, &workspace);
    assert_eq!(tabs_said(cx, window).len(), 2);

    let (window, _workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    assert_eq!(tabs_said(cx, window), ["*acme/widget#1"]);
}

/// A connection added, then removed: the engine takes both as it runs, and the window goes on as it
/// was, what its tabs hold unsaved too.
#[gpui_kit::test]
fn a_change_of_the_connections_keeps_the_tabs_and_what_they_hold(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention), entry(3, Reason::Mention)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    write_in_composer(cx, window, &workspace, session, "not sent yet");
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_item_tab(key(1), window, cx);
        shell.open_item_tab(key(3), window, cx);
        shell.activate(0, window, cx);
    });
    let open = tabs_said(cx, window);
    let before = engine_of(cx, &workspace);
    let frame = cx.update(|cx| workspace.read(cx).shell().unwrap().entity_id());
    let as_it_was = |cx: &mut TestAppContext| {
        assert_eq!(engine_of(cx, &workspace), before, "the engine that ran goes on");
        assert_eq!(cx.update(|cx| workspace.read(cx).shell().unwrap().entity_id()), frame);
        assert_eq!(tabs_said(cx, window), open);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(field_value(window, "session-composer"), "not sent yet");
        })
        .unwrap();
    };

    click(cx, window, "open-settings");
    wait_until(cx, window, |window, _| window.try_find("connections-page").is_some());
    add_public_connection(cx, window, "example");
    wait_until(cx, window, |_, cx| {
        let status = workspace.read(cx).engine().unwrap().status();
        status
            .borrow()
            .connections
            .get("example")
            .is_some_and(|it| it.connected)
    });
    close_settings(cx, window);
    as_it_was(cx);

    click(cx, window, "open-settings");
    open_connection(cx, window, "example");
    let items = menu_items(cx, window, "account-more");
    click(cx, window, items.last().unwrap().1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    wait_until(cx, window, |_, cx| {
        let status = workspace.read(cx).engine().unwrap().status();
        !status.borrow().connections.contains_key("example")
    });
    close_settings(cx, window);
    as_it_was(cx);
}

/// A view's feed removed: its tab closes, as a deleted view's does; the item beside it stays.
#[gpui_kit::test]
fn a_view_whose_feed_is_removed_takes_its_tab_with_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), views_fake());
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES_WITH_BOARD));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_item_tab(key(1), window, cx);
        shell.open_view(ViewId::Board("roadmap".into()), window, cx);
    });
    assert_eq!(tabs_said(cx, window), ["acme/widget#1", "*Roadmap"]);

    click(cx, window, "open-settings");
    open_connection(cx, window, "fake");
    let items = menu_items(cx, window, "feed-more-roadmap");
    let remove = items.iter().find(|(label, _)| label.starts_with("Remove")).unwrap();
    click(cx, window, remove.1.clone());
    wait_until(cx, window, |window, _| {
        window.try_find("ok").is_some() || window.try_find("feed-roadmap").is_none()
    });
    if shown(cx, window, "ok") {
        click(cx, window, "ok");
    }
    wait_until(cx, window, |window, _| window.try_find("feed-roadmap").is_none());
    close_settings(cx, window);
    wait_until(cx, window, |window, _| tabs_now(window).len() == 1);
    assert_eq!(tabs_said(cx, window), ["*acme/widget#1"]);
}

/// A sub-agent's session is not in the sessions' list: its tab comes back all the same, named.
#[gpui_kit::test]
fn a_sub_agents_tab_comes_back(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let parent = start_in_folder(cx, window, &workspace, &dir.0);
    send(cx, window, &workspace, parent, "subagents");
    let child = subagents_of(cx, window, &workspace, parent, 1)[0].key;
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_session(child, window, cx);
    });
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let panel = shell.session_panel(child).unwrap().read(cx);
        panel.model().read(cx).loaded()
    });
    let open = tabs_said(cx, window);
    assert_eq!(open.len(), 2);

    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.active_session() == Some(child)
    });
    assert_eq!(tabs_said(cx, window), open);
}

/// The window closed, Gargouille still running (to the tray): the window opened again has its
/// tabs, a session's saying what its agent does before it is looked at.
#[gpui_kit::test]
fn the_tabs_open_come_back_with_the_window_and_say_what_the_agents_do(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    write_agents(&dir, &[]);
    let setup = setup(&dir, &fake, SOURCES);
    let (window, workspace) = open_workspace(cx, Arc::clone(&setup));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    send(cx, window, &workspace, session, "wait");
    let working = child("session-composer", "stop");
    wait_until(cx, window, |window, _| window.try_find(working.clone()).is_some());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_item_tab(key(1), window, cx);
    });
    let open = tabs_said(cx, window);

    let (window, workspace) = start_again(cx, window, workspace, setup);
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    assert_eq!(tabs_said(cx, window), open);
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        assert!(shell.session_panel(session).is_none(), "not looked at yet");
    });
    let dot = gpui_kit::ElementId::from("tabs-status-0");
    wait_until(cx, window, |window, _| window.try_find(dot.clone()).is_some());
}
