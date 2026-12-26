//! The engine under the window: started again, let go of, unable to start.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille::{Quit, Workspace};
use gargouille_model::Reason;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

use crate::support::{
    Fake, SOURCES, TempDir, background, click, close_window, engine, engine_runs, entry, main_window, open,
    open_workspace, row_id, setup, wait_until, weak_engine,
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

#[gpui_kit::test]
fn a_restart_stops_the_old_engine_before_the_new_one_starts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let old = weak_engine(cx, &workspace);

    cx.update(|cx| workspace.update(cx, |workspace, cx| workspace.restart(cx)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let background = background(cx);
    assert_eq!(
        cx.update(|cx| background.read(cx).runner().read(cx).started_over_a_running_engine()),
        0,
        "the old engine was gone when the new one started"
    );
    assert!(old.upgrade().is_none());
    assert!(engine_runs(cx), "the new one runs");
}

/// An item opened reads its details from its source; a restart meanwhile does not wait for the
/// read: the frame's one-shot reads hold the engine's answers, never the engine.
#[gpui_kit::test]
fn a_restart_does_not_wait_for_an_opened_item_s_details_read(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let read_before = fake.details_read.load(Ordering::SeqCst);
    let (_gate, held) = futures::channel::oneshot::channel::<()>();
    *fake.held_details.lock().unwrap() = Some(held);
    click(cx, window, row_id(1));
    wait_until(cx, window, |_, _| {
        fake.details_read.load(Ordering::SeqCst) > read_before
    });
    let old = weak_engine(cx, &workspace);

    // The source never answers while this runs: the gate is held.
    let background = background(cx);
    cx.update(|cx| workspace.update(cx, Workspace::restart));
    wait_until(cx, window, |_, cx| {
        let runner = background.read(cx).runner().read(cx);
        runner.engine().is_some() && !runner.restarting()
    });
    assert_eq!(
        cx.update(|cx| background.read(cx).runner().read(cx).started_over_a_running_engine()),
        0,
        "the old engine was let go of, not given up on"
    );
    assert!(old.upgrade().is_none());
}

/// The old engine held through a restart (a call in flight, say), the new one starts as soon as
/// it is let go of: a restart waits on the old engine being dropped, never on a clock.
#[gpui_kit::test]
fn a_restart_starts_the_new_engine_once_the_old_one_is_let_go_of(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let old = weak_engine(cx, &workspace);
    let held = old.upgrade().expect("the engine runs");

    cx.update(|cx| workspace.update(cx, |workspace, cx| workspace.restart(cx)));
    cx.run_until_parked();
    assert!(!engine_runs(cx), "not over the old one, still held");

    drop(held);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    assert!(old.upgrade().is_none());
    assert!(engine_runs(cx), "the new one runs");
    let background = background(cx);
    assert_eq!(
        cx.update(|cx| background.read(cx).runner().read(cx).started_over_a_running_engine()),
        0,
        "the old engine was gone when the new one started"
    );
}

/// The engine's restart is the app's, not the window's: the window closed while the restart
/// waits (Gargouille keeps running), the new engine still starts once the old one is let go of.
#[gpui_kit::test]
fn a_restart_goes_on_when_the_window_closes_while_it_waits(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\non_close = \"keep-running\"\n",
    )
    .unwrap();
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let old = weak_engine(cx, &workspace);
    let held = old.upgrade().expect("the engine runs");

    cx.update(|cx| workspace.update(cx, |workspace, cx| workspace.restart(cx)));
    cx.run_until_parked();
    let frame = workspace.downgrade();
    drop(workspace);
    assert!(close_window(cx, window), "closed, Gargouille keeps running");
    assert_eq!(main_window(cx), None);
    assert!(
        frame.upgrade().is_none(),
        "the window's frame goes with it, restart or not"
    );

    drop(held);
    cx.run_until_parked();
    assert!(old.upgrade().is_none());
    assert!(engine_runs(cx), "the new engine runs with no window");
}

/// An old engine still held when the restart gives up: the new one starts over it, and the
/// window says so.
#[gpui_kit::test]
fn a_restart_that_gives_up_waiting_says_so(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let held = engine(cx, &workspace);

    cx.update(|cx| workspace.update(cx, |workspace, cx| workspace.restart(cx)));
    cx.run_until_parked();
    assert!(!engine_runs(cx));
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let background = background(cx);
    assert_eq!(
        cx.update(|cx| background.read(cx).runner().read(cx).started_over_a_running_engine()),
        1
    );
    // Told in the window's corner, once.
    cx.update_window(window, |_, window, cx| {
        use gpui_kit::component::WindowExt as _;
        assert_eq!(window.notifications(cx).len(), 1, "the window says it");
    })
    .unwrap();
    drop(held);
}
