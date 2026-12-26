//! The command palette.

use std::sync::Arc;
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::Reason;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, background, child, click, entry, field_focused, key, open_with_palette,
    open_workspace, palette_find, palette_keys, palette_open, palette_rows, place, row_id, setup, tabs, wait_until,
    weak_engine,
};

/// Clicks the button named `label` in the palette's results.
fn click_palette_button(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let button = window
            .find_all_by_role(Role::Button)
            .into_iter()
            .find(|button| button.label() == Some(label))
            .unwrap_or_else(|| panic!("a button {label}"));
        let id = button.path().last().cloned().expect("an id");
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_palette_sits_in_the_title_bar_and_its_keys_open_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (bar, field) = (window.find("window-bar"), window.find(child("palette", "field")));
        assert!(
            bar.bounds().top() <= field.bounds().top() && field.bounds().bottom() <= bar.bounds().bottom(),
            "in the title bar"
        );
        assert!(!palette_open(window), "closed until asked");
        assert!(
            window.try_find(child("palette", "shortcut")).is_some(),
            "showing its keys"
        );
    })
    .unwrap();
    for keys in [format!("{SECONDARY}-k"), format!("{SECONDARY}-shift-p")] {
        cx.simulate_keystrokes(window, &keys);
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(palette_open(window), "{keys} opens it");
            assert!(
                !palette_rows(window, "commands").is_empty(),
                "the commands, nothing typed"
            );
        })
        .unwrap();
        cx.simulate_keystrokes(window, "escape");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(!palette_open(window), "Escape closes it");
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn the_palette_runs_the_app_s_commands_with_the_keys_nothing_open_lists(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    // What nothing open lists: each place's name and keys.
    let listed: Vec<String> = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (0..)
                .map_while(|at| window.try_find(format!("center-none-shortcut-{at}")))
                .map(|row| {
                    let label = row.label().unwrap_or_default();
                    label.rsplit_once(", ").map_or(label, |(_, keys)| keys).to_owned()
                })
                .collect()
        })
        .unwrap();
    assert_eq!(listed.len(), 4, "the rail's places");
    palette_find(cx, window, "");
    let keys: Vec<String> = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            palette_keys(window, "commands").into_iter().flatten().collect()
        })
        .unwrap();
    for shortcut in &listed {
        assert!(keys.contains(shortcut), "{shortcut} among the commands' keys {keys:?}");
    }
    // A command runs as its keys would, and the palette closes.
    cx.simulate_input(window, "views");
    cx.run_until_parked();
    let rows = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            palette_rows(window, "commands")
        })
        .unwrap();
    assert!(!rows.is_empty() && rows[0].contains("views"), "{rows:?}");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(place(cx, window), ["place-views"], "Enter ran it");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!palette_open(window), "and closed the palette");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_open_item_s_actions_are_commands_while_it_is_open(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    palette_find(cx, window, "done");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(palette_rows(window, "commands").is_empty(), "nothing open, no item's");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "escape escape");
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());

    // Nothing typed, the first result is no write: the item opened lately, then the app's
    // commands, the item's after them.
    palette_find(cx, window, "");
    wait_until(cx, window, |window, _| !palette_rows(window, "recent").is_empty());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(palette_rows(window, "recent"), ["acme/widget#1, Change 1"]);
        let rows = palette_rows(window, "commands");
        assert_eq!(rows[0], "Go to the inbox", "{rows:?}");
    })
    .unwrap();
    cx.simulate_input(window, "tab");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let rows = palette_rows(window, "commands");
        assert!(rows.contains(&"Close the tab".to_owned()), "{rows:?}");
        assert!(
            !rows.contains(&"Next tab".to_owned()),
            "one tab: nowhere to go {rows:?}"
        );
    })
    .unwrap();
    for _ in 0.."tab".len() {
        cx.simulate_keystrokes(window, "backspace");
    }
    cx.simulate_input(window, "done");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            palette_rows(window, "commands"),
            ["Done, acme/widget#1"],
            "the open item's"
        );
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |_, _| fake.done.lock().unwrap().contains(&key(1)));
}

#[gpui_kit::test]
fn an_item_found_in_the_palette_opens_in_a_tab(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Mention)];
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());

    palette_find(cx, window, "acme/widget#2");
    wait_until(cx, window, |window, _| !palette_rows(window, "items").is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            palette_rows(window, "items")[0],
            "acme/widget#2, Change 2",
            "the reference first"
        );
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(
        tabs(cx, window),
        [("acme/widget#2".to_owned(), true)],
        "opened in a tab"
    );

    // Free text, chosen with a click.
    palette_find(cx, window, "change");
    wait_until(cx, window, |window, _| palette_rows(window, "items").len() == 2);
    cx.update_window(window, |_, window, cx| {
        let at = palette_rows(window, "items")
            .iter()
            .position(|row| row.contains("Change 1"))
            .expect("change 1 found");
        window.click(format!("palette-items-{at}"), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        tabs(cx, window),
        [("acme/widget#2".to_owned(), false), ("acme/widget#1".to_owned(), true)]
    );
}

#[gpui_kit::test]
fn a_link_pasted_in_the_palette_opens_its_item_stored_or_not(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let mut unseen = entry(7, Reason::Mention).item;
    unseen.title = "Not in any feed".into();
    fake.found.lock().unwrap().push(unseen);
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());

    // Stored: the item itself.
    palette_find(cx, window, "https://example.com/acme/widget/pull/1");
    wait_until(cx, window, |window, _| !palette_rows(window, "link").is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(palette_rows(window, "link"), ["acme/widget#1, Change 1"]);
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)]);

    // Not stored: offered, read only once chosen, then opened.
    palette_find(cx, window, "https://example.com/acme/widget/pull/7");
    wait_until(cx, window, |window, _| !palette_rows(window, "link").is_empty());
    cx.update_window(window, |_, window, _| {
        let rows = palette_rows(window, "link");
        assert_eq!(rows.len(), 1);
        assert!(rows[0].contains("acme/widget#7"), "{rows:?}");
    })
    .unwrap();
    assert!(fake.looked_up.lock().unwrap().is_empty(), "nothing read while typing");
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |_, _| fake.looked_up.lock().unwrap().contains(&key(7)));
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::Tab)
            .iter()
            .any(|tab| tab.label() == Some("acme/widget#7"))
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!palette_open(window), "the palette closed as it opened");
    })
    .unwrap();
    wait_until(cx, window, |window, _| focus_within(window, "start-composer"));
}

#[gpui_kit::test]
fn a_link_read_after_the_user_moved_on_takes_neither_the_keys_nor_the_centre(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    fake.found.lock().unwrap().push(entry(7, Reason::Mention).item);
    let (release, held) = futures::channel::oneshot::channel();
    *fake.held_lookup.lock().unwrap() = Some(held);
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    // Item 1 open, its composer with the keys.
    palette_find(cx, window, "acme/widget#1");
    wait_until(cx, window, |window, _| !palette_rows(window, "items").is_empty());
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |window, _| focus_within(window, "start-composer"));

    // A link not stored, read slowly; meanwhile the user goes back to the composer.
    palette_find(cx, window, "https://example.com/acme/widget/pull/7");
    wait_until(cx, window, |window, _| !palette_rows(window, "link").is_empty());
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |_, _| fake.looked_up.lock().unwrap().contains(&key(7)));
    cx.update_window(window, |_, window, cx| window.click("start-composer", cx))
        .unwrap();
    wait_until(cx, window, |window, _| focus_within(window, "start-composer"));
    release.send(()).unwrap();
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        tabs(cx, window),
        [("acme/widget#1".to_owned(), true)],
        "the tab the user is in stays in front"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(focus_within(window, "start-composer"), "the keys stay where they went");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_forges_are_searched_only_when_chosen_and_what_they_find_opens(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut far = entry(40, Reason::Mention).item;
    far.title = "Crash on start".into();
    *fake.search.lock().unwrap() = Some(Ok(vec![far]));
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    palette_find(cx, window, "crash");
    wait_until(cx, window, |window, _| !palette_rows(window, "forges").is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(palette_rows(window, "forges"), ["Search Fake for “crash”"]);
    })
    .unwrap();
    assert!(fake.searched.lock().unwrap().is_empty(), "nothing asked while typing");

    // Its only result: Enter chooses it.
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |window, _| !palette_rows(window, "forge-fake").is_empty());
    assert_eq!(*fake.searched.lock().unwrap(), ["crash"], "asked once chosen");
    cx.update_window(window, |_, window, _| {
        assert_eq!(palette_rows(window, "forge-fake"), ["acme/widget#40, Crash on start"]);
        assert!(palette_open(window), "still open, the focus in its field");
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.click("palette-forge-fake-0", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        tabs(cx, window),
        [("acme/widget#40".to_owned(), true)],
        "opened like a stored one"
    );
}

#[gpui_kit::test]
fn a_forge_search_that_fails_says_why_and_tries_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.search.lock().unwrap() = Some(Err("the forge is down".into()));
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    palette_find(cx, window, "crash");
    wait_until(cx, window, |window, _| !palette_rows(window, "forges").is_empty());
    cx.update_window(window, |_, window, cx| window.click("palette-forges-0", cx))
        .unwrap();
    // In the forge's section: what went wrong, and Try again.
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .any(|line| line.label().is_some_and(|said| said.contains("the forge is down")))
    });
    let mut far = entry(40, Reason::Mention).item;
    far.title = "Crash on start".into();
    *fake.search.lock().unwrap() = Some(Ok(vec![far]));
    click_palette_button(cx, window, "Try again");
    wait_until(cx, window, |window, _| !palette_rows(window, "forge-fake").is_empty());
    assert_eq!(*fake.searched.lock().unwrap(), ["crash", "crash"]);
}

/// Whether what has the focus is within `id`.
fn focus_within(window: &Window, id: &str) -> bool {
    let id = gpui_kit::ElementId::from(id.to_owned());
    window
        .elements()
        .iter()
        .any(|element| element.focused() == Some(true) && element.path().contains(&id))
}

#[gpui_kit::test]
fn enter_before_the_search_answers_opens_what_the_text_typed_finds(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut cold = entry(2, Reason::Mention);
    cold.item.title = "Cache is cold".into();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), cold];
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());

    palette_find(cx, window, "cache");
    wait_until(cx, window, |window, _| palette_rows(window, "items").len() == 1);
    // A new text, and Enter at once: what it finds opens, not what the last one found.
    cx.simulate_keystrokes(window, "escape");
    cx.simulate_input(window, "acme/widget#1");
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |window, _| !window.find_all_by_role(Role::Tab).is_empty());
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)]);
}

#[gpui_kit::test]
fn an_item_opened_from_the_palette_takes_the_keys_and_escape_gives_them_back(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());

    palette_find(cx, window, "acme/widget#1");
    wait_until(cx, window, |window, _| !palette_rows(window, "items").is_empty());
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |window, _| focus_within(window, "start-composer"));

    // A click into the field, then Escape: the keys go back to the composer.
    cx.update_window(window, |_, window, cx| window.click(child("palette", "field"), cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(palette_open(window), "the click opened it");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "escape");
    wait_until(cx, window, |window, _| {
        !palette_open(window) && focus_within(window, "start-composer")
    });
}

#[gpui_kit::test]
fn a_link_that_could_not_be_read_is_read_again_by_try_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake.found.lock().unwrap().push(entry(7, Reason::Mention).item);
    *fake.refuse_lookup.lock().unwrap() = Some("the forge is down".into());
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    palette_find(cx, window, "https://example.com/acme/widget/pull/7");
    wait_until(cx, window, |window, _| !palette_rows(window, "link").is_empty());
    cx.simulate_keystrokes(window, "enter");
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .any(|line| line.label().is_some_and(|said| said.contains("the forge is down")))
    });
    click_palette_button(cx, window, "Try again");
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::Tab)
            .iter()
            .any(|tab| tab.label() == Some("acme/widget#7"))
    });
    assert_eq!(*fake.looked_up.lock().unwrap(), [key(7), key(7)], "asked again");
}

#[gpui_kit::test]
fn a_forge_s_results_leave_out_the_items_listed_above_them(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut stored = entry(3, Reason::Mention);
    stored.item.title = "Crash in the parser".into();
    *fake.entries.lock().unwrap() = vec![stored.clone()];
    let mut far = entry(40, Reason::Mention).item;
    far.title = "Crash on start".into();
    *fake.search.lock().unwrap() = Some(Ok(vec![stored.item, far]));
    let window = open_with_palette(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());

    palette_find(cx, window, "crash");
    wait_until(cx, window, |window, _| !palette_rows(window, "forges").is_empty());
    cx.update_window(window, |_, window, cx| window.click("palette-forges-0", cx))
        .unwrap();
    wait_until(cx, window, |window, _| !palette_rows(window, "forge-fake").is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(palette_rows(window, "items"), ["acme/widget#3, Crash in the parser"]);
        assert_eq!(
            palette_rows(window, "forge-fake"),
            ["acme/widget#40, Crash on start"],
            "listed once"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_new_session_command_opens_a_draft_its_field_with_the_keys(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.try_find(child("palette", "field")).is_some()
    });

    palette_find(cx, window, "new session");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(palette_rows(window, "commands"), ["Start a new session"]);
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, window), [("New session".to_owned(), true)], "a draft, at once");
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        assert!(shell.active_draft().is_some(), "the draft is the active tab");
    });
    assert!(field_focused(cx, window, "draft-composer"), "its field takes the keys");
    assert!(
        cx.update_window(window, |_, window, _| window
            .try_find("new-session-folder-input")
            .is_none())
            .unwrap(),
        "not the old form"
    );
}

#[gpui_kit::test]
fn nothing_typed_the_palette_lists_the_items_opened_lately_first_and_keeps_them_across_a_restart(
    cx: &mut TestAppContext,
) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Mention),
        entry(3, Reason::Mention),
    ];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.try_find(child("palette", "field")).is_some() && window.try_find(row_id(3)).is_some()
    });
    palette_find(cx, window, "");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(palette_rows(window, "recent").is_empty(), "nothing opened yet");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();

    // Opened, then closed: the latest first.
    click(cx, window, row_id(2));
    click(cx, window, row_id(1));
    for _ in 0..2 {
        cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
        cx.run_until_parked();
    }
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new(), "both closed");
    palette_find(cx, window, "");
    wait_until(cx, window, |window, _| palette_rows(window, "recent").len() == 2);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            palette_rows(window, "recent"),
            ["acme/widget#1, Change 1", "acme/widget#2, Change 2"]
        );
        let (recent, commands) = (window.find("palette-recent-0"), window.find("palette-commands-0"));
        assert!(
            recent.bounds().bottom() <= commands.bounds().top(),
            "before the commands"
        );
    })
    .unwrap();
    // Typed, then emptied: nothing typed again, the same list.
    cx.simulate_input(window, "a");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(palette_rows(window, "recent").is_empty(), "not while text is typed");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "backspace");
    wait_until(cx, window, |window, _| palette_rows(window, "recent").len() == 2);
    // The arrows start on the first: Enter opens it.
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)]);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    cx.run_until_parked();

    // A new engine reads them back; the palette let go of the old one.
    let old = weak_engine(cx, &workspace);
    cx.update(|cx| workspace.update(cx, Workspace::restart));
    wait_until(cx, window, |window, _| {
        window.try_find(child("palette", "field")).is_some() && window.try_find(row_id(3)).is_some()
    });
    assert!(old.upgrade().is_none(), "the old engine is let go of");
    let background = background(cx);
    assert_eq!(
        cx.update(|cx| background.read(cx).runner().read(cx).started_over_a_running_engine()),
        0,
        "let go of before the new one started, not given up on"
    );
    palette_find(cx, window, "");
    wait_until(cx, window, |window, _| {
        palette_rows(window, "recent") == ["acme/widget#1, Change 1", "acme/widget#2, Change 2"]
    });
}
