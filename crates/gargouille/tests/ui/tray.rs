//! The tray icon (#100): its menu, and what is chosen in it.

use std::sync::Arc;
use std::time::Duration;

use gargouille_model::Reason;
use gargouille_platform::tray::{TrayEntry, TrayMenu};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use crate::support::{
    BRIEF_PROVIDERS, Fake, FakeDesktop, TempDir, background, close_window, dialog_text, engine_runs, entry,
    fresh_entry, groups_named, groups_when, key, leave, main_window, open, open_workspace, posted, read_now, row_id,
    settle, setup_full, setup_on, tabs, wait_posted, wait_tray, wait_until,
};

/// The id of the entry at `path` in `entries`: the submenus' texts (as they start), then its text.
fn entry_id(entries: &[TrayEntry], path: &[&str]) -> String {
    let (first, rest) = path.split_first().expect("a path");
    for entry in entries {
        match entry {
            TrayEntry::Action { id, text } if rest.is_empty() && text == first => return id.clone(),
            TrayEntry::Submenu { text, entries } if !rest.is_empty() && text.starts_with(first) => {
                return entry_id(entries, rest);
            }
            _ => {}
        }
    }
    panic!("no {path:?} in {entries:#?}")
}

/// The texts of `entries`, a submenu's as `text ›`.
fn entry_texts(entries: &[TrayEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| match entry {
            TrayEntry::Header(text) | TrayEntry::Action { text, .. } => text.clone(),
            TrayEntry::Submenu { text, .. } => format!("{text} ›"),
            TrayEntry::Separator => "—".to_owned(),
        })
        .collect()
}

/// Waits until the main window is open; it.
#[track_caller]
fn wait_window(cx: &mut TestAppContext) -> AnyWindowHandle {
    for _ in 0..500 {
        cx.run_until_parked();
        if let Some(window) = main_window(cx) {
            return window;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no window opened");
}

#[gpui_kit::test]
fn the_tray_says_what_needs_me_and_its_menu_acts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::ReviewRequested)];
    let desktop = Arc::new(FakeDesktop::default());
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());

    let menu = wait_tray(cx, &desktop, |menu| menu.needs_you);
    assert_eq!(
        entry_texts(&menu.entries),
        [
            "2 need you",
            "Needs you (2) ›",
            "—",
            "Pause notifications ›",
            "Sync now",
            "—",
            "Open Gargouille",
            "Quit Gargouille"
        ]
    );
    assert_eq!(
        menu.status, "2 need you",
        "what the icon's tooltip says after the app's name"
    );
    let TrayEntry::Submenu { entries: needs, .. } = &menu.entries[1] else {
        panic!()
    };
    assert_eq!(
        entry_texts(needs),
        [
            "acme/widget#2  Change 2 ›",
            "acme/widget#1  Change 1 ›",
            "—",
            "Open the inbox"
        ],
        "as the inbox orders them"
    );
    let TrayEntry::Submenu { entries: item, .. } = &needs[1] else {
        panic!()
    };
    assert_eq!(
        entry_texts(item),
        ["Open", "Mark done", "Move to Later", "—", "Open in the browser"]
    );

    // Mark done from the tray: it leaves Needs you.
    desktop.choose(Some(&entry_id(
        &menu.entries,
        &["Needs you", "acme/widget#1", "Mark done"],
    )));
    let menu = wait_tray(cx, &desktop, |menu| {
        menu.entries[0] == TrayEntry::Header("1 needs you".to_owned())
    });
    // Later, too: nothing needs me, no dot.
    desktop.choose(Some(&entry_id(
        &menu.entries,
        &["Needs you", "acme/widget#2", "Move to Later"],
    )));
    let menu = wait_tray(cx, &desktop, |menu| !menu.needs_you);
    assert_eq!(menu.entries[0], TrayEntry::Header("Nothing needs you".to_owned()));
    assert_eq!(menu.status, "");

    // With the window closed, Open opens it, on an item when it is the item's Open.
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), None);
    assert!(desktop.menu().is_some(), "the icon stays");
    desktop.choose(Some(&entry_id(&menu.entries, &["Open Gargouille"])));
    let reopened = wait_window(cx);
    wait_until(cx, reopened, |window, _| window.try_find("place-inbox").is_some());

    // Quit, nothing working: it quits, and the icon goes.
    desktop.choose(Some(&entry_id(&menu.entries, &["Quit Gargouille"])));
    cx.run_until_parked();
    assert!(!engine_runs(cx));
    assert!(desktop.menu().is_none(), "the icon went");
}

/// Sorted by the agent, the tray says what the inbox does: its Needs you is the agent's, not the
/// rules' (change 2 needs you by the rules, but its brief says it is handled).
#[gpui_kit::test]
fn sorted_by_the_agent_the_tray_says_what_the_agent_says_needs_you(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Mention),
        entry(3, Reason::Subscribed),
        entry(4, Reason::Author),
    ];
    let desktop = Arc::new(FakeDesktop::default());
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    groups_when(cx, window, &["dismissed"], |groups| groups[0].2 == "2");
    assert_eq!(
        groups_named(cx, window, &["needs-me", "dismissed"])
            .iter()
            .map(|group| group.2.clone())
            .collect::<Vec<_>>(),
        ["1", "2"],
        "the agent sorted the inbox"
    );
    let menu = wait_tray(cx, &desktop, |menu| {
        menu.entries[0] == TrayEntry::Header("1 needs you".to_owned())
    });
    assert_eq!(menu.status, "1 needs you");
    assert!(menu.needs_you);
    let TrayEntry::Submenu { text, entries: needs } = &menu.entries[1] else {
        panic!()
    };
    assert_eq!(text, "Needs you (1)");
    assert_eq!(entry_texts(needs), ["acme/widget#1  Change 1 ›", "—", "Open the inbox"]);
}

/// Sorted by the agent, an item's submenu in the tray names the group Later is: For your
/// information, as the row menu does.
#[gpui_kit::test]
fn sorted_by_the_agent_the_tray_names_the_agents_groups(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Mention)];
    let desktop = Arc::new(FakeDesktop::default());
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let item = |menu: &TrayMenu| {
        let TrayEntry::Submenu { entries: needs, .. } = &menu.entries[1] else {
            return Vec::new();
        };
        needs
            .iter()
            .find_map(|entry| match entry {
                TrayEntry::Submenu { text, entries } if text.starts_with("acme/widget#1") => Some(entry_texts(entries)),
                _ => None,
            })
            .unwrap_or_default()
    };
    let menu = wait_tray(cx, &desktop, |menu| {
        item(menu)
            .iter()
            .any(|text| text.starts_with("Move to") && text != "Move to Later")
    });
    assert_eq!(
        item(&menu),
        [
            "Open",
            "Mark done",
            "Move to For your information",
            "—",
            "Open in the browser"
        ]
    );
}

#[gpui_kit::test]
fn a_click_in_the_tray_acts_on_its_item_even_once_the_menu_changed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let desktop = Arc::new(FakeDesktop::default());
    let (window, workspace) = open_workspace(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    let menu = wait_tray(cx, &desktop, |menu| menu.needs_you);
    // What the user clicks, in the menu as it was.
    let done_1 = entry_id(&menu.entries, &["Needs you", "acme/widget#1", "Mark done"]);

    // Meanwhile a newer item comes first.
    fresh_entry(&fake, 2);
    read_now(cx, &workspace);
    wait_tray(cx, &desktop, |menu| {
        menu.entries[0] == TrayEntry::Header("2 need you".to_owned())
    });
    desktop.choose(Some(&done_1));
    let menu = wait_tray(cx, &desktop, |menu| {
        menu.entries[0] == TrayEntry::Header("1 needs you".to_owned())
    });
    let TrayEntry::Submenu { entries: needs, .. } = &menu.entries[1] else {
        panic!()
    };
    assert_eq!(
        entry_texts(needs)[0],
        "acme/widget#2  Change 2 ›",
        "the newer one still needs me"
    );
    wait_until(cx, window, |_, _| fake.done.lock().unwrap().contains(&key(1)));
    assert_eq!(
        *fake.done.lock().unwrap(),
        [key(1)],
        "the one clicked is done, at its source"
    );

    // Clicked again, for an item no longer in the menu: nothing.
    desktop.choose(Some(&done_1));
    settle(cx);
    let after = wait_tray(cx, &desktop, |_| true);
    assert_eq!(after.entries[0], TrayEntry::Header("1 needs you".to_owned()));
}

#[gpui_kit::test]
fn when_the_engine_cannot_start_the_tray_still_opens_and_quits(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop::default());
    let _window = open(
        cx,
        setup_full(
            &dir,
            &fake,
            "[[connection]]\nid = \"x\"\n",
            Vec::new(),
            Arc::clone(&desktop),
        ),
    );
    let menu = wait_tray(cx, &desktop, |_| true);
    assert_eq!(
        entry_texts(&menu.entries),
        ["Gargouille could not start", "—", "Open Gargouille", "Quit Gargouille"]
    );
    assert!(!menu.needs_you);
    desktop.choose(Some(&entry_id(&menu.entries, &["Quit Gargouille"])));
    cx.run_until_parked();
    assert!(desktop.menu().is_none(), "quit: the icon went");
}

#[gpui_kit::test]
fn an_item_opens_from_the_tray_with_the_window_closed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(4, Reason::ReviewRequested)];
    let desktop = Arc::new(FakeDesktop::default());
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    let menu = wait_tray(cx, &desktop, |menu| menu.needs_you);
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();

    desktop.choose(Some(&entry_id(&menu.entries, &["Needs you", "acme/widget#4", "Open"])));
    let window = wait_window(cx);
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    assert_eq!(tabs(cx, window), [("acme/widget#4".to_owned(), true)]);
}

#[gpui_kit::test]
fn paused_from_the_tray_a_new_item_is_not_told(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop::default());
    let (window, workspace) = open_workspace(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    leave(cx, window);
    let menu = wait_tray(cx, &desktop, |_| true);

    desktop.choose(Some(&entry_id(&menu.entries, &["Pause notifications", "For 1 hour"])));
    let menu = wait_tray(cx, &desktop, |menu| {
        menu.entries[0] == TrayEntry::Header("Nothing needs you · notifications paused".to_owned())
    });
    fresh_entry(&fake, 4);
    read_now(cx, &workspace);
    wait_until(cx, window, |window, _| window.try_find(row_id(4)).is_some());
    settle(cx);
    assert_eq!(posted(cx), Vec::<(String, String)>::new(), "paused");

    desktop.choose(Some(&entry_id(&menu.entries, &["Resume notifications"])));
    wait_tray(cx, &desktop, |menu| {
        entry_texts(&menu.entries).contains(&"Pause notifications ›".to_owned())
    });
    fresh_entry(&fake, 5);
    read_now(cx, &workspace);
    wait_posted(cx, 1);
}

#[gpui_kit::test]
fn with_the_tray_turned_off_no_icon_shows_and_the_first_close_says_so(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("notifications.toml"), "version = 1\ntray = false\n").unwrap();
    let desktop = Arc::new(FakeDesktop {
        shown: true,
        ..FakeDesktop::default()
    });
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    settle(cx);
    assert!(desktop.menu().is_none(), "no icon");
    assert!(!close_window(cx, window));
    assert!(dialog_text(cx, window).contains("Your desktop shows no tray icon"));
}

#[gpui_kit::test]
fn where_the_desktop_shows_the_tray_the_first_close_says_its_icon_stays(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop {
        shown: true,
        ..FakeDesktop::default()
    });
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let background = background(cx);
    wait_until(cx, window, |_, cx| background.read(cx).tray_shown());
    assert!(!close_window(cx, window));
    assert!(dialog_text(cx, window).contains("Its icon stays in the system tray."));
}
