//! What Gargouille tells through the desktop, and what it only counts.

use std::sync::Arc;
use std::time::Duration;

use gargouille::Workspace;
use gargouille::state::Interrupt;
use gargouille_model::Reason;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, click, click_posted, decorate_client_side, engine, entry, fresh_entry, key,
    leave, open_workspace, painted, permission_request, posted, question_request, read_now, row_id, send,
    session_model, settings_shown, settle, setup, start_in_folder, tabs, title, wait_posted, wait_until, write_agents,
    write_first_message,
};

/// Waits until the window's title is `expected`.
#[track_caller]
fn wait_title(cx: &mut TestAppContext, window: AnyWindowHandle, expected: &str) {
    for _ in 0..500 {
        if title(cx, window) == expected {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the title stays {:?}, not {expected:?}", title(cx, window));
}

/// What the bridge tells the window from now on.
fn interrupts(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
) -> std::rc::Rc<std::cell::RefCell<Vec<Interrupt>>> {
    let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let keep = std::rc::Rc::clone(&told);
    cx.update(|cx| {
        let bridge = workspace
            .read(cx)
            .shell()
            .expect("the engine runs")
            .read(cx)
            .bridge()
            .clone();
        cx.subscribe(&bridge, move |_, interrupt: &Interrupt, _| {
            keep.borrow_mut().push(interrupt.clone());
        })
        .detach();
    });
    told
}

#[gpui_kit::test]
fn a_new_item_that_needs_me_is_not_told_while_i_am_in_the_window(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    assert_eq!(title(cx, window), "Gargouille", "nothing needs me yet");

    let told = interrupts(cx, &workspace);
    fresh_entry(&fake, 4);
    read_now(cx, &workspace);
    // The inbox shows it, and the title counts it.
    wait_until(cx, window, |window, _| window.try_find(row_id(4)).is_some());
    // The bridge told the window about it: the window chose not to tell the system.
    wait_until(cx, window, |_, _| {
        told.borrow()
            .iter()
            .any(|told| matches!(told, Interrupt::Item { key, .. } if *key == self::key(4)))
    });
    assert_eq!(posted(cx), Vec::<(String, String)>::new(), "nothing goes to the system");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("notification").is_none(), "nor in the window");
    })
    .unwrap();
    assert_eq!(title(cx, window), "Gargouille (1)");
    // The title bar the app draws says the same.
    decorate_client_side(cx, window);
    wait_until(cx, window, |window, _| {
        window
            .try_find("window-bar")
            .is_some_and(|bar| bar.label() == Some("Gargouille (1)"))
    });
}

#[gpui_kit::test]
fn a_new_item_that_needs_me_is_told_while_i_am_away_and_a_click_opens_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    // The settings left open are not in the way of what it opens.
    click(cx, window, "open-settings");
    leave(cx, window);

    fresh_entry(&fake, 4);
    read_now(cx, &workspace);
    wait_posted(cx, 1);
    wait_until(cx, window, |window, _| window.try_find(row_id(4)).is_some());
    assert_eq!(
        posted(cx),
        [("Needs you".to_owned(), "Change 4".to_owned())],
        "told once"
    );
    // Read again: still told once.
    read_now(cx, &workspace);
    settle(cx);
    assert_eq!(posted(cx).len(), 1, "told once");
    assert_eq!(title(cx, window), "Gargouille (1)");

    click_posted(cx);
    wait_until(cx, window, |window, _| window.try_find("item-done").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.is_window_active(), "the window comes forward");
        assert_eq!(
            window.find(row_id(4)).selected(),
            Some(true),
            "the item it told about is open"
        );
    })
    .unwrap();
    assert_eq!(tabs(cx, window), [("acme/widget#4".to_owned(), true)], "in its tab");
    assert!(!settings_shown(cx, window), "the settings closed");
}

#[gpui_kit::test]
fn an_agents_permission_while_i_am_in_the_window_is_counted_not_told(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "permission");
    let (seq, _) = permission_request(cx, window, &model);
    // Counted when the bridge told the window about it: the window chose not to tell the system.
    wait_title(cx, window, "Gargouille (1)");
    assert_eq!(posted(cx), Vec::<(String, String)>::new(), "I see it already");

    cx.update_window(window, |_, window, cx| {
        window.click(format!("session-permission-{seq}-option-0"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| painted(window).contains("selected allow"));
    assert_eq!(title(cx, window), "Gargouille", "answered");
}

#[gpui_kit::test]
fn an_agents_requests_while_i_am_away_are_told_once_each_and_a_click_opens_its_session(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);
    leave(cx, window);

    // A permission and a question at once.
    send(cx, window, &workspace, key, "permission-wait");
    permission_request(cx, window, &model);
    question_request(cx, window, &model);
    wait_posted(cx, 2);
    settle(cx);
    let told = posted(cx);
    assert_eq!(told.len(), 2, "once each: {told:?}");
    assert_eq!(told[0].0, "Asks for your permission");
    assert!(told[0].1.contains("Edit README.md"), "what it asks: {:?}", told[0].1);
    assert_eq!(told[1].0, "Asks you a question");
    assert_eq!(title(cx, window), "Gargouille (2)", "both wait for me");

    // Elsewhere in the meantime: its tab closed.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    click_posted(cx);
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let active = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session());
    assert_eq!(active, Some(key), "its session's tab");
    cx.update_window(window, |_, window, _| {
        assert!(window.is_window_active(), "the window comes forward");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_request_answered_while_its_events_are_missed_is_no_longer_counted(cx: &mut TestAppContext) {
    use gargouille_model::agent::PermissionAnswer;

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);
    let engine = engine(cx, &workspace);
    let busy = futures::executor::block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();

    // A permission and a question at once: both wait.
    send(cx, window, &workspace, key, "permission-wait");
    let (_, permission) = permission_request(cx, window, &model);
    question_request(cx, window, &model);
    wait_title(cx, window, "Gargouille (2)");

    // While the window does nothing, the permission is answered (elsewhere), then another session
    // floods the events: its closing is dropped before the window reads it. The question still
    // waits, so the session still does.
    futures::executor::block_on(engine.answer_permission(permission, PermissionAnswer::Cancelled)).unwrap();
    for turn in 0..60 {
        futures::executor::block_on(engine.prompt_text(busy, format!("turn {turn}"))).unwrap();
    }
    wait_title(cx, window, "Gargouille (1)");
}

#[gpui_kit::test]
fn a_click_on_what_a_session_about_an_item_asks_opens_the_items_tab(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the session shows in the item's tab");
    let model = session_model(cx, &workspace, key);
    leave(cx, window);

    send(cx, window, &workspace, key, "question");
    question_request(cx, window, &model);
    wait_posted(cx, 1);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());

    click_posted(cx);
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    assert_eq!(
        tabs(cx, window),
        [("Work on acme/widget#1".to_owned(), true)],
        "the item's tab"
    );
    let active = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session());
    assert_eq!(active, Some(key), "showing the session");
}
