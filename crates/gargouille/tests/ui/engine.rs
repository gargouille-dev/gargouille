//! The engine under the window: unable to start, started once it can be, let go of.

use std::sync::Arc;

use gargouille::Quit;
use gargouille_model::Reason;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

use crate::support::{
    Fake, SOURCES, TempDir, add_public_connection, click, close_settings, entry, key, let_it_save, open,
    open_workspace, row_id, settings_shown, setup, start_again, tabs, ui_state_file, wait_until, weak_engine,
    with_shell,
};

#[gpui_kit::test]
fn an_engine_that_cannot_start_is_shown(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, "[[connection]]\nid = \"x\"\n"));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let failed = window.find("engine-failed");
        assert_eq!(failed.label(), Some("Gargouille could not start"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn quitting_lets_go_of_the_engine_so_it_drains(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = weak_engine(cx, &workspace);
    drop(workspace);

    cx.dispatch_action(window, Quit);
    cx.run_until_parked();
    assert!(
        engine.upgrade().is_none(),
        "the window lets go of the engine without waiting to be closed"
    );
    // Quitting closes the window, as the platform does.
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(engine.upgrade().is_none(), "nothing holds the engine once quit");
}

/// What kept the engine from starting is corrected: a change in the settings starts it, and the
/// frame, its tabs as they were left, takes the place of the error under the settings.
#[gpui_kit::test]
fn an_engine_that_could_not_start_does_once_the_settings_change(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention), entry(3, Reason::Mention)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    with_shell(cx, window, &workspace, |shell, window, cx| {
        shell.open_item_tab(key(1), window, cx);
        shell.open_item_tab(key(3), window, cx);
        shell.activate(0, window, cx);
    });
    let agents = dir.0.join("agents.toml");
    std::fs::write(&agents, "not = [toml").unwrap();
    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    assert!(cx.update(|cx| workspace.read(cx).stopped().is_some()));
    let_it_save(cx);
    let kept = std::fs::read_to_string(ui_state_file(&dir)).unwrap();
    assert!(kept.contains("kind = \"item\""), "{kept}");

    std::fs::write(&agents, "version = 2\n").unwrap();
    click(cx, window, "open-settings");
    wait_until(cx, window, |window, _| window.try_find("connections-page").is_some());
    add_public_connection(cx, window, "example");
    wait_until(cx, window, |_, cx| workspace.read(cx).shell().is_some());
    assert!(settings_shown(cx, window), "over the frame, now there");
    close_settings(cx, window);
    let (one, three) = ("acme/widget#1".to_owned(), "acme/widget#3".to_owned());
    assert_eq!(tabs(cx, window), [(one.clone(), true), (three.clone(), false)]);
    // The keys reach the new frame.
    cx.simulate_keystrokes(window, "ctrl-tab");
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    assert_eq!(tabs(cx, window), [(one, false), (three, true)]);
}
