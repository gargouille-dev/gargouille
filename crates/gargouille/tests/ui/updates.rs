//! The app updating itself (docs/updates.md): what it looks for, and what the user asks for.

use std::sync::{Arc, Mutex};

use gargouille::CheckForUpdates;
use gargouille_update::{Blocked, Updates};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use crate::support::{
    Fake, FakeUpdater, SOURCES, TempDir, background, choose, click, dialog_action, dialog_text, engine_runs,
    menu_items, open, open_workspace, permission_request, press, send, session_model, setup, setup_updating,
    start_in_folder, wait_until, write_agents,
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
    wait_until(cx, window, |window, _| window.try_find("status-version").is_some());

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

/// The label of `id`, once it is drawn.
fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).and_then(|button| button.label().map(str::to_owned))
    })
    .unwrap()
}

/// A newer version installed shows in the title bar, until it is hidden; a click restarts into it.
#[gpui_kit::test]
fn the_title_bar_restarts_into_a_newer_version(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let updater = updater(&[Ok("9.0.0"), Ok("9.0.1")]);
    let window = open(cx, setup_updating(&dir, &fake, &updater));
    assert_eq!(
        label(cx, window, "update-restart").as_deref(),
        Some("Restart to update")
    );
    assert_eq!(told(cx, window), 0, "the title bar says enough");

    click(cx, window, "update-hide");
    assert_eq!(label(cx, window, "update-restart"), None);
    cx.executor().advance_clock(gargouille_update::CHECK_EVERY);
    assert!(label(cx, window, "update-restart").is_some(), "a newer one shows");

    let restarted = cx.expect_restart();
    click(cx, window, "update-restart");
    cx.run_until_parked();
    let (path, arguments) = futures::FutureExt::now_or_never(restarted)
        .expect("it restarts")
        .unwrap();
    assert_eq!(
        (path, arguments.len()),
        (None, 0),
        "the same app, opened as the user does"
    );
}

/// With nothing newer, or where a package manager updates the app, the title bar says nothing.
#[gpui_kit::test]
fn the_title_bar_says_nothing_of_no_update(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup_updating(&dir, &fake, &updater(&[])));
    assert!(label(cx, window, "open-settings").is_some());
    for id in ["update-restart", "update-failed", "update-progress"] {
        assert_eq!(label(cx, window, id), None, "{id}");
    }
}

/// While agents work, restarting asks first; Later leaves them, and the button.
#[gpui_kit::test]
fn restarting_asks_first_while_an_agent_works(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup_updating(&dir, &fake, &updater(&[Ok("9.0.0")])));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);
    send(cx, window, &workspace, key, "permission-wait");
    permission_request(cx, window, &model);
    let background = background(cx);
    wait_until(cx, window, |_, cx| background.read(cx).working(cx).len() == 1);

    let mut restarted = cx.expect_restart();
    click(cx, window, "update-restart");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    let asked = dialog_text(cx, window);
    assert!(asked.contains("Restart while 1 agent is working?"), "{asked}");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_none());
    assert!(restarted.try_recv().unwrap().is_none(), "later");
    assert!(engine_runs(cx));

    click(cx, window, "update-restart");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    click(cx, window, dialog_action(0));
    cx.run_until_parked();
    assert!(restarted.try_recv().unwrap().is_some(), "now");
}

/// Restarting is done once, however many times it is asked for: two new copies, or one with the
/// installer on Windows, would race.
#[gpui_kit::test]
fn restarting_twice_restarts_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup_updating(&dir, &fake, &updater(&[Ok("9.0.0")])));
    assert!(label(cx, window, "update-restart").is_some());
    let mut first = cx.expect_restart();
    cx.update(|cx| {
        gargouille::app::background::Background::restart_to_update(cx);
        gargouille::app::background::Background::restart_to_update(cx);
    });
    cx.run_until_parked();
    assert!(first.try_recv().unwrap().is_some(), "restarted");

    let mut again = cx.expect_restart();
    cx.dispatch_action(window, gargouille::RestartToUpdate);
    cx.run_until_parked();
    assert!(again.try_recv().unwrap().is_none(), "not again");
}

/// An update the user asked for that fails says so in the title bar: why, and trying again.
#[gpui_kit::test]
fn an_update_asked_for_that_fails_says_why_and_tries_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let updater = updater(&[Err("offline"), Ok("9.0.0"), Ok("9.0.0")]);
    *updater.download_fails.lock().unwrap() = Some("signature mismatch");
    let window = open(cx, setup_updating(&dir, &fake, &updater));
    cx.run_until_parked();
    cx.dispatch_action(window, CheckForUpdates);
    assert_eq!(label(cx, window, "update-failed").as_deref(), Some("Update failed"));

    click(cx, window, "update-failed");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    let said = dialog_text(cx, window);
    assert!(said.contains("Gargouille 9.0.0 could not be installed"), "{said}");
    assert!(said.contains("signature mismatch"), "{said}");
    click(cx, window, dialog_action(1));
    assert!(label(cx, window, "update-restart").is_some(), "tried again");
}

/// Where the app can't be replaced while it runs (Windows), quitting leaves the installation to
/// `main`: unseen after a plain quit, the app started again after "Restart to update".
#[gpui_kit::test]
fn where_the_app_must_quit_first_it_is_installed_after(cx: &mut TestAppContext) {
    for again in [false, true] {
        let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
        let updater = Arc::new(FakeUpdater {
            checks: Mutex::new([Ok("9.0.0")].into()),
            replaced_after_quitting: true,
            ..FakeUpdater::default()
        });
        let setup = setup_updating(&dir, &fake, &updater);
        let after = setup.after_quitting.clone();
        let window = open(cx, setup);
        assert!(label(cx, window, "update-restart").is_some());
        let mut restarted = cx.expect_restart();
        if again {
            click(cx, window, "update-restart");
        } else {
            cx.update(gargouille::app::background::Background::quit);
        }
        cx.run_until_parked();
        assert!(updater.installed.lock().unwrap().is_empty(), "the app still runs");
        assert!(restarted.try_recv().unwrap().is_none(), "its installer starts it");

        after.install().unwrap();
        assert_eq!(*updater.installed.lock().unwrap(), ["9.0.0"]);
        assert_eq!(updater.started_again.load(std::sync::atomic::Ordering::SeqCst), again);
    }
}
