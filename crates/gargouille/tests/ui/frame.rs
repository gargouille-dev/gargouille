//! The frame: the places, the side panel and its width, the shortcuts, what `ui.toml` keeps of them.

use std::sync::Arc;

use gargouille::{OpenSettings, Quit, Workspace};
use gargouille_model::Reason;
use gargouille_ui::SidePanelWidth;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Rems, Role, TestAppContext, point};

use crate::support::{
    Fake, NO_PLACE, SECONDARY, SOURCES, TempDir, child, click, close_settings, engine_of, entry, key, let_it_save,
    margin, open, open_workspace, panel_shown, place, press, rail_selected, row_id, settings_shown, setup, tab_to,
    tabs, ui_state_file, wait_until,
};

#[gpui_kit::test]
fn every_label_comes_from_the_translations(cx: &mut TestAppContext) {
    // A missing key is shown as the key itself (`inbox.group.done`): no label may look like one.
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    cx.update_window(window, |_, window, _| {
        for element in window.elements() {
            let Some(label) = element.label() else { continue };
            assert!(
                label.contains(' ') || !label.contains('.'),
                "{:?} shows {label:?}, a missing translation key",
                element.path()
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn quit_is_bound_to_the_platform_shortcut(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let _ = open(cx, setup(&dir, &fake, SOURCES));
    let bound = cx.update(|cx| {
        cx.key_bindings()
            .borrow()
            .bindings_for_action(&Quit)
            .any(|binding| format!("{:?}", binding.keystrokes()).contains('q'))
    });
    assert!(bound, "Quit has no key binding");
}

/// Drags the edge between the list and the centre by `by` pixels.
fn drag_list_edge(cx: &mut TestAppContext, window: AnyWindowHandle, by: f32) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let list = window.find("inbox-panel").bounds();
        // The edge is the gap right of the list.
        let from = point(list.right() + Pixels::from(2.0), list.center().y);
        window.drag(from, point(from.x + Pixels::from(by), from.y), cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_window_is_frame_h(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    cx.update_window(window, |_, window, _| {
        let regions = [
            ("window", Role::Application, "Gargouille"),
            ("rail", Role::Navigation, "Places"),
            ("place-inbox", Role::Link, "Inbox"),
            ("place-agents", Role::Link, "Agents"),
            ("place-views", Role::Link, "Views"),
            ("open-settings", Role::Button, "Settings"),
            ("inbox-panel", Role::Region, "Inbox"),
            ("center", Role::Main, "Open item"),
            ("status", Role::Status, "Status"),
        ];
        for (id, role, label) in regions {
            let element = window.find(id);
            assert_eq!(element.role(), Some(role), "{id}");
            assert_eq!(element.label(), Some(label), "{id}");
        }
        assert_eq!(
            window.find("place-inbox").selected(),
            Some(true),
            "it opens on the inbox"
        );
        assert!(window.try_find("center-none").is_some(), "nothing open yet");
        assert!(window.try_find(margin()).is_none(), "nor a margin for it");
    })
    .unwrap();
}

/// With nothing open the centre has no tab bar, nor the rule under it: it says what to do
/// (open an item from the Inbox or a view, start a session); the bar comes back with a tab.
#[gpui_kit::test]
fn nothing_open_shows_what_to_do_and_no_tab_bar(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let nothing_open = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("tabs").is_none(), "no tab bar");
            assert!(window.try_find("head").is_none(), "nor the head and its rule");
            let empty = window.find("center-none");
            assert_eq!(empty.role(), Some(Role::Status));
            assert_eq!(empty.label(), Some("Nothing open"));
            let start = window.find("center-none-start");
            assert_eq!(start.role(), Some(Role::Button));
            assert_eq!(start.label(), Some("New session"));
        })
        .unwrap();
    };
    nothing_open(cx);

    click(cx, window, row_id(1));
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)]);
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("tabs").is_some(), "the tab bar is back");
        assert!(window.try_find("head").is_some(), "and its head");
        assert!(window.try_find("center-none").is_none());
    })
    .unwrap();

    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    nothing_open(cx);

    // Its button opens a new session's draft, no form asking anything.
    click(cx, window, "center-none-start");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("draft-panel").is_some());
        assert!(
            window
                .try_find(gpui_kit::ElementId::from(("dialog-action", 0usize)))
                .is_none()
        );
    })
    .unwrap();
}

/// With nothing open the centre lists the main shortcuts: the rail's places, in its order and
/// named as it names them, each with the keys its action is bound to; pressing them shows it.
#[gpui_kit::test]
fn nothing_open_lists_the_places_shortcuts_as_bound(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    // The rail's places, top to bottom, then the settings: their names and ids.
    let mut shortcuts: Vec<(String, String)> = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let rail = gpui_kit::ElementId::from("rail");
            let mut places: Vec<_> = window
                .find_all_by_role(Role::Link)
                .into_iter()
                .filter(|link| link.path().contains(&rail))
                .collect();
            places.sort_by(|a, b| a.bounds().top().partial_cmp(&b.bounds().top()).unwrap());
            places
                .into_iter()
                .map(|place| {
                    let id = place.path().last().map_or_else(String::new, ToString::to_string);
                    (place.label().unwrap_or_default().to_owned(), id)
                })
                .collect()
        })
        .unwrap();
    assert_eq!(shortcuts.len(), 3, "the rail's places: {shortcuts:?}");
    shortcuts.push(("Settings".to_owned(), "open-settings".to_owned()));
    // What each place's keys do: its action, as the app binds it.
    let action = |id: &str| -> Box<dyn gpui_kit::Action> {
        match id {
            "place-inbox" => Box::new(gargouille::ShowInbox),
            "place-agents" => Box::new(gargouille::ShowAgents),
            "place-views" => Box::new(gargouille::ShowViews),
            "open-settings" => Box::new(OpenSettings),
            other => panic!("no action known for {other}"),
        }
    };
    // The keys of each: its last binding of a single keystroke.
    let bound = |cx: &mut TestAppContext| -> Vec<gpui_kit::Keystroke> {
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            shortcuts
                .iter()
                .map(|(name, id)| {
                    keymap
                        .bindings_for_action(action(id).as_ref())
                        .rev()
                        .find_map(|binding| match binding.keystrokes() {
                            [keys] => Some(keys.inner().clone()),
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("{name} is bound"))
                })
                .collect()
        })
    };
    let rows = |cx: &mut TestAppContext| -> Vec<String> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let list = window.find(child("center-none", "shortcuts"));
            assert_eq!(list.role(), Some(Role::List));
            (0..)
                .map_while(|at| window.try_find(format!("center-none-shortcut-{at}")))
                .map(|row| {
                    assert_eq!(row.role(), Some(Role::ListItem));
                    row.label().unwrap_or_default().to_owned()
                })
                .collect()
        })
        .unwrap()
    };
    let keys = bound(cx);
    let expected: Vec<String> = shortcuts
        .iter()
        .zip(&keys)
        .map(|((name, _), keys)| format!("{name}, {}", gpui_kit::component::kbd::Kbd::format(keys)))
        .collect();
    assert_eq!(
        rows(cx),
        expected,
        "the rail's places, in its order, then the settings, with their keys"
    );

    // A chord bound over a place's keys leaves them shown: the list shows single keys alone.
    cx.update(|cx| {
        cx.bind_keys([gpui_kit::KeyBinding::new(
            "ctrl-k v",
            gargouille::ShowViews,
            Some("Workspace"),
        )]);
    });
    assert_eq!(rows(cx), expected, "a chord on top hides no place");

    // Each shortcut shown does what it says: pressing its keys shows its place.
    for ((name, id), keys) in shortcuts.iter().zip(keys) {
        cx.dispatch_keystroke(window, keys);
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            if id == "open-settings" {
                assert!(window.try_find("settings-tree").is_some(), "{name}");
            } else {
                assert_eq!(window.find(id.clone()).selected(), Some(true), "{name}");
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn switching_places_moves_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)]);
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    let before = cx
        .update_window(window, |_, window, _| {
            (
                window.find("inbox-panel").bounds(),
                window.find("tabs").bounds(),
                window.find(margin()).bounds(),
            )
        })
        .unwrap();

    for (place_id, panel, empty) in [
        ("place-agents", "agents-panel", "agents-empty"),
        ("place-views", "views-panel", "views-list"),
    ] {
        cx.update_window(window, |_, window, cx| window.click(place_id, cx))
            .unwrap();
        assert_eq!(place(cx, window), [place_id]);
        assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)], "the same tabs");
        cx.update_window(window, |_, window, _| {
            assert!(window.try_find(empty).is_some(), "{place_id} shows its list");
            assert!(window.try_find("inbox-panel").is_none(), "the inbox's list is gone");
            assert_eq!(
                window.find(panel).bounds(),
                before.0,
                "{panel}: the list keeps its place and width"
            );
            assert_eq!(window.find("tabs").bounds(), before.1, "the tab bar does not move");
            assert_eq!(window.find(margin()).bounds(), before.2, "nor the margin");
            assert!(window.try_find("item-done").is_some(), "the item stays open");
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn the_keyboard_moves_through_places_and_tabs(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find(row_id(3)).is_some()
    });

    cx.simulate_keystrokes(window, &format!("{SECONDARY}-2"));
    assert_eq!(place(cx, window), ["place-agents"]);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-3"));
    assert_eq!(place(cx, window), ["place-views"]);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-1"));
    assert_eq!(place(cx, window), ["place-inbox"]);

    for number in [1, 3] {
        cx.update_window(window, |_, window, cx| window.click(row_id(number), cx))
            .unwrap();
    }
    let active = |cx: &mut TestAppContext| tabs(cx, window).into_iter().position(|(_, active)| active);
    assert_eq!(active(cx), Some(1));
    cx.simulate_keystrokes(window, "ctrl-tab");
    assert_eq!(active(cx), Some(0), "past the last, the first");
    cx.simulate_keystrokes(window, "ctrl-tab");
    assert_eq!(active(cx), Some(1));
    cx.simulate_keystrokes(window, "ctrl-shift-tab");
    assert_eq!(active(cx), Some(0));
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(row_id(1)).selected(),
            Some(true),
            "the list follows the tab"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_list_width_is_stored_and_read_at_start(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let window = open(cx, Arc::clone(&setup));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let default = cx.update(|cx| SidePanelWidth::get(cx));

    drag_list_edge(cx, window, 60.0);
    let dragged = cx.update(|cx| SidePanelWidth::get(cx));
    assert!(dragged.0 > default.0, "the drag widened the list: {dragged:?}");
    let_it_save(cx);
    let written = std::fs::read_to_string(ui_state_file(&dir)).expect("ui.toml is written");
    let (version, width) = written.split_once('\n').unwrap();
    assert_eq!(version, "version = 1");
    let width: f32 = width.trim().trim_start_matches("side_panel_width = ").parse().unwrap();
    assert!((width - dragged.0).abs() < 0.01, "{written}");

    // The next window reads it: closed, then opened again on a file a previous run left.
    std::fs::write(ui_state_file(&dir), "version = 1\nside_panel_width = 25.0\n").unwrap();
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    let next = open(cx, setup);
    wait_until(cx, next, |window, _| window.try_find("inbox-empty").is_some());
    assert_eq!(cx.update(|cx| SidePanelWidth::get(cx)), Rems(25.0));
}

#[gpui_kit::test]
fn every_places_side_panel_collapses_from_its_header_and_the_rail_brings_it_back(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    for (place_id, header, panel, label) in [
        ("place-inbox", "inbox-header", "inbox-panel", "Hide Inbox"),
        ("place-agents", "agents-header", "agents-panel", "Hide Agents"),
        ("place-views", "views-header", "views-panel", "Hide Views"),
    ] {
        click(cx, window, place_id);
        assert!(panel_shown(cx, window, panel), "{panel}");
        cx.update_window(window, |_, window, _| {
            let button = window.find(child(header, "collapse"));
            assert_eq!(button.role(), Some(Role::Button), "{header}");
            assert_eq!(button.label(), Some(label), "{header}");
        })
        .unwrap();
        click(cx, window, child(header, "collapse"));
        assert!(!panel_shown(cx, window, panel), "{panel} collapsed");
        cx.update_window(window, |_, window, _| {
            assert!(window.try_find("rail").is_some(), "the rail stays");
            assert!(window.try_find("center").is_some(), "the centre takes the room");
        })
        .unwrap();
        // The place's own entry in the rail, clicked again, shows it.
        click(cx, window, place_id);
        assert!(panel_shown(cx, window, panel), "{place_id} brings {panel} back");
    }
}

#[gpui_kit::test]
fn no_place_is_selected_while_the_side_panel_is_collapsed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    assert_eq!(rail_selected(cx, window), ["place-inbox"]);
    for (place_id, header, panel) in [
        ("place-inbox", "inbox-header", "inbox-panel"),
        ("place-agents", "agents-header", "agents-panel"),
    ] {
        click(cx, window, place_id);
        click(cx, window, child(header, "collapse"));
        assert!(!panel_shown(cx, window, panel), "{panel} collapsed");
        assert_eq!(rail_selected(cx, window), NO_PLACE, "{place_id}: nothing selected");
        // The shortcut shows it again, and the place it shows is selected.
        cx.simulate_keystrokes(window, &format!("{SECONDARY}-b"));
        assert!(panel_shown(cx, window, panel), "{panel} shown");
        assert_eq!(rail_selected(cx, window), [place_id]);
    }
    // Collapsed, another place clicked shows its list and is selected.
    click(cx, window, child("agents-header", "collapse"));
    assert_eq!(rail_selected(cx, window), NO_PLACE);
    click(cx, window, "place-views");
    assert!(panel_shown(cx, window, "views-panel"));
    assert_eq!(rail_selected(cx, window), ["place-views"]);
}

#[gpui_kit::test]
fn a_shortcut_collapses_and_shows_the_side_panel_and_a_place_shows_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    // Keys alone, nothing else to redraw the window: each toggle shows.
    for shown in [false, true, false, true] {
        cx.simulate_keystrokes(window, &format!("{SECONDARY}-b"));
        assert_eq!(panel_shown(cx, window, "inbox-panel"), shown);
    }
    // The header's button, by the keyboard: Tab to it, Enter.
    let hide = child("inbox-header", "collapse");
    tab_to(cx, window, &hide);
    press(cx, window, "enter");
    assert!(
        !panel_shown(cx, window, "inbox-panel"),
        "Enter on its button collapses it"
    );
    // The active place's shortcut shows it again.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-1"));
    assert!(panel_shown(cx, window, "inbox-panel"), "the place's shortcut shows it");

    cx.simulate_keystrokes(window, &format!("{SECONDARY}-b"));
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-2"));
    assert_eq!(place(cx, window), ["place-agents"]);
    assert!(
        panel_shown(cx, window, "agents-panel"),
        "going to a place shows its list"
    );
}

#[gpui_kit::test]
fn the_side_panel_collapsed_is_stored_and_read_at_start(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let window = open(cx, Arc::clone(&setup));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    click(cx, window, child("inbox-header", "collapse"));
    let_it_save(cx);
    let written = std::fs::read_to_string(ui_state_file(&dir)).expect("ui.toml is written");
    assert!(written.starts_with("version = 1\n"), "{written}");
    assert!(written.contains("side_panel_collapsed = true"), "{written}");

    click(cx, window, "place-inbox");
    let_it_save(cx);
    let written = std::fs::read_to_string(ui_state_file(&dir)).unwrap();
    assert!(
        !written.contains("side_panel_collapsed"),
        "shown is the default: {written}"
    );

    // The next window reads it.
    std::fs::write(ui_state_file(&dir), "version = 1\nside_panel_collapsed = true\n").unwrap();
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    let next = open(cx, setup);
    wait_until(cx, next, |window, _| window.try_find("rail").is_some());
    cx.run_until_parked();
    assert!(!panel_shown(cx, next, "inbox-panel"), "it starts collapsed");
    click(cx, next, "place-inbox");
    assert!(panel_shown(cx, next, "inbox-panel"));
}

/// Starts on a `ui.toml` saying `text`, which is not read; after a resize, the file is written
/// anew, or left as it is.
fn starts_without_reading(cx: &mut TestAppContext, text: &str, rewritten: bool) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::create_dir_all(dir.0.join("state")).unwrap();
    std::fs::write(ui_state_file(&dir), text).unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    assert_eq!(
        cx.update(|cx| SidePanelWidth::get(cx)),
        SidePanelWidth::default().0,
        "{text:?} is not read"
    );

    drag_list_edge(cx, window, 60.0);
    assert_ne!(cx.update(|cx| SidePanelWidth::get(cx)), SidePanelWidth::default().0);
    let_it_save(cx);
    let after = std::fs::read_to_string(ui_state_file(&dir)).unwrap();
    if rewritten {
        assert!(
            after.starts_with("version = 1\nside_panel_width = "),
            "{text:?}: {after}"
        );
    } else {
        assert_eq!(after, text, "a newer Gargouille's file is left as it is");
    }
}

#[gpui_kit::test]
fn a_ui_state_file_without_a_version_is_not_read_and_written_anew(cx: &mut TestAppContext) {
    starts_without_reading(cx, "side_panel_width = 25.0\n", true);
}

#[gpui_kit::test]
fn a_ui_state_file_of_an_older_version_is_not_read_and_written_anew(cx: &mut TestAppContext) {
    // Version 1 is the first: an older one is a version there is none of.
    starts_without_reading(cx, "version = 0\nside_panel_width = 25.0\n", true);
}

#[gpui_kit::test]
fn a_ui_state_file_of_a_newer_gargouille_is_not_read_and_left_alone(cx: &mut TestAppContext) {
    starts_without_reading(cx, "version = 2\nside_panel_width = 25.0\n", false);
}

/// The window's shortcuts reach the workspace: the places, the tabs (with two open), closing a
/// tab, the settings.
#[track_caller]
fn the_shortcuts_work(cx: &mut TestAppContext, window: AnyWindowHandle) {
    // A frame first: keys go where the last frame put the focus.
    let _ = place(cx, window);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-3"));
    assert_eq!(place(cx, window), ["place-views"], "the places' shortcuts");
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-1"));
    assert_eq!(place(cx, window), ["place-inbox"]);

    let open = tabs(cx, window);
    assert!(open.len() >= 2, "two tabs open: {open:?}");
    let active = |cx: &mut TestAppContext| tabs(cx, window).into_iter().position(|(_, active)| active);
    let before = active(cx);
    cx.simulate_keystrokes(window, "ctrl-tab");
    assert_ne!(active(cx), before, "the next tab");
    cx.simulate_keystrokes(window, "ctrl-shift-tab");
    assert_eq!(active(cx), before, "the previous tab");
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window).len(), open.len() - 1, "closing the tab");

    let settings = if cfg!(target_os = "macos") { "cmd-," } else { "ctrl-," };
    cx.simulate_keystrokes(window, settings);
    cx.run_until_parked();
    assert!(settings_shown(cx, window), "the settings' shortcut");
    close_settings(cx, window);
}

/// Opens items 1 and 3 from the inbox, in two tabs: the inbox's list has the focus.
fn open_two(cx: &mut TestAppContext, window: AnyWindowHandle) {
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find(row_id(3)).is_some()
    });
    for number in [1, 3] {
        cx.update_window(window, |_, window, cx| window.click(row_id(number), cx))
            .unwrap();
    }
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("inbox-rows").focused(),
            Some(true),
            "the click focused the list"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_shortcuts_survive_leaving_the_place_that_had_the_focus(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let (window, _) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    open_two(cx, window);

    // The list goes with its place, and the focus with it.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-2"));
    assert_eq!(place(cx, window), ["place-agents"]);
    the_shortcuts_work(cx, window);
}

#[gpui_kit::test]
fn the_shortcuts_survive_closing_the_tab_that_had_the_focus(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(3, Reason::Mention),
        entry(5, Reason::Mention),
    ];
    let (window, _) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(5)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(5), cx))
        .unwrap();
    open_two(cx, window);

    // Something in the item's tab takes the focus (Tab reaches it), then its tab closes.
    let mut there = false;
    for _ in 0..40 {
        there = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("item-done").focused() == Some(true)
            })
            .unwrap();
        if there {
            break;
        }
        cx.update_window(window, |_, window, cx| window.focus_next(cx)).unwrap();
        cx.run_until_parked();
    }
    assert!(there, "Tab reaches the item's button");
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window).len(), 2);
    the_shortcuts_work(cx, window);
}

#[gpui_kit::test]
fn the_shortcuts_survive_a_restart(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    open_two(cx, window);

    // As after the settings changed the files: a new frame, without the list that had the focus.
    let before = engine_of(cx, &workspace);
    cx.update(|cx| workspace.update(cx, Workspace::restart));
    cx.run_until_parked();
    assert_ne!(engine_of(cx, &workspace), before, "restarted");
    open_two_again(cx, window, &workspace);
    the_shortcuts_work(cx, window);
}

/// After a restart: items 1 and 3 opened again, through the frame (a click would focus the list).
fn open_two_again(cx: &mut TestAppContext, window: AnyWindowHandle, workspace: &gpui_kit::Entity<Workspace>) {
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find(row_id(3)).is_some()
    });
    let shell = cx.update(|cx| workspace.read(cx).shell().expect("the engine started").clone());
    cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_item(key(1), window, cx);
            shell.open_item(key(3), window, cx);
        });
    })
    .unwrap();
}

/// Sets the side panels' width, as a drag does.
fn set_width(cx: &mut TestAppContext, rems: f32) {
    cx.update(|cx| SidePanelWidth::set(Rems(rems), cx));
    cx.run_until_parked();
}

/// Opens the window on a `ui.toml` saying `text`, if any; waits for the inbox.
fn open_on_ui_state(
    cx: &mut TestAppContext,
    dir: &TempDir,
    text: Option<&str>,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let fake = Arc::new(Fake::default());
    if let Some(text) = text {
        std::fs::create_dir_all(dir.0.join("state")).unwrap();
        std::fs::write(ui_state_file(dir), text).unwrap();
    }
    let (window, workspace) = open_workspace(cx, setup(dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    (window, workspace)
}

const SAVED_25: &str = "version = 1\nside_panel_width = 25.0\n";

#[gpui_kit::test]
fn resizing_away_and_back_before_it_saves_writes_nothing(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let _window = open_on_ui_state(cx, &dir, Some(SAVED_25));
    set_width(cx, 28.0);
    set_width(cx, 25.0);
    let_it_save(cx);
    assert_eq!(std::fs::read_to_string(ui_state_file(&dir)).unwrap(), SAVED_25);
}

#[gpui_kit::test]
fn a_width_that_could_not_be_written_is_written_on_the_next_change(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let _window = open_on_ui_state(cx, &dir, None);
    // A file where the state directory should be, once it was read: nothing can be written in it.
    std::fs::write(dir.0.join("state"), "").unwrap();
    set_width(cx, 28.0);
    let_it_save(cx);
    assert!(!ui_state_file(&dir).exists());

    std::fs::remove_file(dir.0.join("state")).unwrap();
    // Away and back to the width that was not written: it still is not on disk.
    set_width(cx, 30.0);
    set_width(cx, 28.0);
    let_it_save(cx);
    assert_eq!(
        std::fs::read_to_string(ui_state_file(&dir)).unwrap(),
        "version = 1\nside_panel_width = 28.0\n"
    );
}

#[gpui_kit::test]
fn closing_the_window_before_it_saves_saves(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, workspace) = open_on_ui_state(cx, &dir, Some(SAVED_25));
    set_width(cx, 28.0);
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    let gone = workspace.downgrade();
    drop(workspace);
    // The window goes once the update is over, and the workspace with it.
    cx.update(|_| ());
    cx.run_until_parked();
    assert!(gone.upgrade().is_none(), "the workspace is gone");
    assert_eq!(
        std::fs::read_to_string(ui_state_file(&dir)).unwrap(),
        "version = 1\nside_panel_width = 28.0\n"
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_ui_state_file_that_cannot_be_read_is_not_overwritten(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = TempDir::new();
    std::fs::create_dir_all(dir.0.join("state")).unwrap();
    std::fs::write(ui_state_file(&dir), SAVED_25).unwrap();
    let file = ui_state_file(&dir);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&file).is_ok() {
        // Root reads anything: there is nothing to check.
        eprintln!("skipped: the file is readable without permissions");
        return;
    }
    let _window = open_on_ui_state(cx, &dir, None);
    set_width(cx, 28.0);
    let_it_save(cx);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), SAVED_25, "left as it is");
}

#[gpui_kit::test]
fn a_window_without_a_stored_width_starts_at_the_default(cx: &mut TestAppContext) {
    let first = TempDir::new();
    let _first = open_on_ui_state(cx, &first, Some(SAVED_25));
    assert_eq!(cx.update(|cx| SidePanelWidth::get(cx)), Rems(25.0));
    let second = TempDir::new();
    let _second = open_on_ui_state(cx, &second, None);
    assert_eq!(
        cx.update(|cx| SidePanelWidth::get(cx)),
        SidePanelWidth::default().0,
        "not the other window's"
    );
}
