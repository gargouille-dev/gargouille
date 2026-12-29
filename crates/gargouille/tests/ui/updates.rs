//! The app updating itself (docs/updates.md): what it looks for, and what the user asks for.

use std::sync::{Arc, Mutex};

use gargouille::CheckForUpdates;
use gargouille_update::{Blocked, Updates};
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use crate::support::{
    Fake, FakeUpdater, SOURCES, TempDir, choose, click, dialog_text, menu_items, open, press, setup, setup_updating,
    wait_until,
};

fn updater(checks: &[Result<&'static str, &'static str>]) -> Arc<FakeUpdater> {
    Arc::new(FakeUpdater {
        checks: Mutex::new(checks.iter().copied().collect()),
        ..FakeUpdater::default()
    })
}

/// The version's menu, opened, as it says it; closed again.
fn version_menu(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    menu_items(cx, window, "status-version");
    let said = dialog_text(cx, window);
    press(cx, window, "escape");
    said
}

/// How many notifications the window shows.
fn told(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    use gpui_kit::component::WindowExt as _;
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .unwrap()
}

/// Started, the app looks for a newer version by itself; the version's menu says what the last
/// check found, and turns it off.
#[gpui_kit::test]
fn the_version_menu_says_the_last_check_and_turns_updates_off(cx: &mut TestAppContext) {
    let (dir, fake, updater) = (TempDir::new(), Arc::new(Fake::default()), updater(&[]));
    let window = open(cx, setup_updating(&dir, &fake, &updater));
    wait_until(cx, window, |window, _| {
        gpui_kit::test::TestWindowExt::try_find(window, "status-version").is_some()
    });

    let menu = version_menu(cx, window);
    assert!(menu.contains("Up to date, checked just now"), "{menu}");
    let settings = dir.0.join("settings.toml");
    assert!(!settings.exists(), "on by default, nothing written");

    menu_items(cx, window, "status-version");
    choose(cx, window, "Update automatically");
    let written = std::fs::read_to_string(&settings).unwrap();
    assert!(written.contains("[updates]\nautomatic = false"), "{written}");
}

/// Asked by the user, a check tells what it found; one the app does by itself says nothing.
#[gpui_kit::test]
fn a_check_asked_for_tells_what_it_found(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let updater = updater(&[Err("no network"), Err("no network"), Ok("9.0.0")]);
    let window = open(cx, setup_updating(&dir, &fake, &updater));
    cx.run_until_parked();
    let menu = version_menu(cx, window);
    assert!(menu.contains("Failed just now"), "{menu}");
    assert!(
        !menu.contains("Couldn't check for updates"),
        "it looked by itself: {menu}"
    );

    click(cx, window, "status-version");
    choose(cx, window, "Check for updates");
    assert_eq!(told(cx, window), 1, "why it failed");

    cx.dispatch_action(window, CheckForUpdates);
    assert_eq!(told(cx, window), 2, "what is out");
    assert_eq!(*updater.installed.lock().unwrap(), ["9.0.0"]);
}

/// Turned off in `settings.toml`, the app asks nothing of the update server by itself.
#[gpui_kit::test]
fn turned_off_it_checks_only_when_asked(cx: &mut TestAppContext) {
    let (dir, fake, updater) = (TempDir::new(), Arc::new(Fake::default()), updater(&[Ok("9.0.0")]));
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n[updates]\nautomatic = false\n",
    )
    .unwrap();
    let window = open(cx, setup_updating(&dir, &fake, &updater));
    cx.executor().advance_clock(gargouille_update::CHECK_EVERY * 2);
    cx.run_until_parked();
    assert_eq!(updater.checks.lock().unwrap().len(), 1, "nothing asked");

    cx.dispatch_action(window, CheckForUpdates);
    cx.run_until_parked();
    assert_eq!(*updater.installed.lock().unwrap(), ["9.0.0"]);
}

/// Where the app can't be replaced, nothing is looked for: the version's menu says so, and what to
/// do about it.
#[gpui_kit::test]
fn blocked_it_says_why_and_what_to_do(cx: &mut TestAppContext) {
    for (why, what) in [
        (Blocked::ReadOnly, "move it to your Applications folder"),
        (Blocked::NotAllowed, "Your account may not replace it"),
    ] {
        let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
        let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
        setup.updates = Updates::Blocked(why);
        let window = open(cx, Arc::new(setup));
        let menu = version_menu(cx, window);
        assert!(menu.contains("Gargouille can't update itself here"), "{menu}");
        assert!(!menu.contains("Update automatically"), "{menu}");

        cx.dispatch_action(window, CheckForUpdates);
        cx.run_until_parked();
        let said = dialog_text(cx, window);
        assert!(said.contains(what), "{said}");
        cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
    }
}
