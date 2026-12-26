//! Background mode (#99): closing and quitting, the title bar, the Background portal and starting at login
//! (#101, #102).

use std::sync::Arc;
use std::time::Duration;

use gargouille::{Quit, Setup};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use crate::support::{
    DesktopAnswer, Fake, FakeDesktop, SOURCES, TempDir, background, child, click, click_posted, close_window,
    decorate_client_side, dialog_action, dialog_text, engine, engine_runs, fresh_entry, main_window, notices, open,
    open_workspace, painted, permission_request, posted, press, send, session_model, settings_shown, settle, setup,
    setup_on, start_in_folder, tab_says, tabs, wait_grant, wait_posted, wait_tray, wait_until, write_agents,
};

#[gpui_kit::test]
fn closing_twice_asks_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    assert!(!close_window(cx, window));
    assert!(!close_window(cx, window));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_all(dialog_action(1)).len(), 1, "one dialog");
    })
    .unwrap();
}

#[gpui_kit::test]
fn quitting_twice_while_an_agent_works_asks_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);
    send(cx, window, &workspace, key, "permission-wait");
    permission_request(cx, window, &model);
    let background = background(cx);
    wait_until(cx, window, |_, cx| background.read(cx).working(cx).len() == 1);

    cx.dispatch_action(window, Quit);
    cx.run_until_parked();
    cx.dispatch_action(window, Quit);
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find_all(dialog_action(1)).len(), 1, "one dialog");
    })
    .unwrap();
}

/// The settings are a dialog too: one open says nothing of whether the prompt still is.
#[gpui_kit::test]
fn quitting_asks_again_over_the_settings_once_the_first_prompt_was_dismissed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);
    send(cx, window, &workspace, key, "permission-wait");
    permission_request(cx, window, &model);
    let background = background(cx);
    wait_until(cx, window, |_, cx| background.read(cx).working(cx).len() == 1);
    click(cx, window, "open-settings");

    for _ in 0..2 {
        cx.update(gargouille::app::background::Background::quit);
        wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
        press(cx, window, "escape");
        wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_none());
        assert!(settings_shown(cx, window), "Escape closes only the prompt");
    }
}

/// `notifications.toml` as written.
fn notifications_file(dir: &TempDir) -> String {
    std::fs::read_to_string(dir.0.join("notifications.toml")).unwrap_or_default()
}

#[gpui_kit::test]
fn the_first_close_asks_and_keep_running_keeps_syncing_and_telling(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = engine(cx, &workspace);

    assert!(!close_window(cx, window), "the first close asks first");
    let asked = dialog_text(cx, window);
    assert!(asked.contains("Keep Gargouille running?"), "{asked}");
    assert!(asked.contains("Settings › Notifications can change it."), "{asked}");
    cx.update_window(window, |_, window, cx| {
        let remember = window.find("close-remember");
        assert_eq!(remember.label(), Some("Don't ask again"));
        assert_eq!(remember.checked(), Some(true), "remembered by default");
        window.click(dialog_action(1), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), None, "the window closed");
    assert!(engine_runs(cx), "Gargouille keeps running");
    assert!(
        notifications_file(&dir).contains("on_close = \"keep-running\""),
        "remembered: {}",
        notifications_file(&dir)
    );

    // Still syncing, and telling: no window to be in.
    fresh_entry(&fake, 4);
    engine.sync_now();
    wait_posted(cx, 1);
    assert_eq!(posted(cx), [("Needs you".to_owned(), "Change 4".to_owned())]);

    // A click opens a window, on the item.
    click_posted(cx);
    let mut reopened = None;
    for _ in 0..500 {
        cx.run_until_parked();
        reopened = main_window(cx);
        if reopened.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let reopened = reopened.expect("a window opened");
    wait_until(cx, reopened, |window, _| window.try_find("item-done").is_some());
    assert_eq!(tabs(cx, reopened), [("acme/widget#4".to_owned(), true)], "on its tab");

    // Remembered: closing again does not ask.
    assert!(close_window(cx, reopened), "closes at once");
    assert_eq!(main_window(cx), None);
    assert!(engine_runs(cx));
}

#[gpui_kit::test]
fn the_first_close_unticked_asks_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    assert!(!close_window(cx, window));
    cx.update_window(window, |_, window, cx| {
        window.click("close-remember", cx);
        window.render_frame(cx);
        assert_eq!(window.find("close-remember").checked(), Some(false));
        window.click(dialog_action(1), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), None, "the window closed");
    assert_eq!(notifications_file(&dir), "", "nothing remembered");

    let background = background(cx);
    let opening = cx.update(|cx| gargouille::app::background::Background::show_window(&background, cx));
    cx.run_until_parked();
    let (window, _) = futures::FutureExt::now_or_never(opening).unwrap().unwrap();
    assert!(!close_window(cx, window), "asks again");
}

#[gpui_kit::test]
fn with_background_mode_off_closing_quits(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("notifications.toml"), "version = 1\non_close = \"quit\"\n").unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    close_window(cx, window);
    assert!(!engine_runs(cx), "quitting stops the engine");
}

#[gpui_kit::test]
fn the_title_bar_is_drawn_in_every_window_slim_where_the_system_decorates_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    // The test platform's windows are decorated by the system: the bar is a slim strip there
    // (macOS and Windows draw theirs over the system's, whatever the decorations).
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let bar = window.find("window-bar");
        assert_eq!(bar.label(), Some("Gargouille"), "named by the title");
        if cfg!(target_os = "linux") {
            assert_eq!(bar.role(), Some(Role::Group), "not a second title bar");
            assert!(
                window.try_find(child("window-bar", "close")).is_none(),
                "the system's buttons, not ours"
            );
        }
        let field = window.find(child("palette", "field"));
        assert!(
            bar.bounds().top() <= field.bounds().top() && field.bounds().bottom() <= bar.bounds().bottom(),
            "the palette in its middle"
        );
    })
    .unwrap();

    decorate_client_side(cx, window);
    wait_until(cx, window, |window, _| window.try_find("window-bar").is_some());
    cx.update_window(window, |_, window, _| {
        let bar = window.find("window-bar");
        assert_eq!(bar.role(), Some(Role::TitleBar));
        assert_eq!(bar.label(), Some("Gargouille"));
        let main = window.find(child("window", "center"));
        assert!(
            bar.bounds().bottom() <= main.bounds().top(),
            "over the window's content"
        );
        #[cfg(not(target_os = "macos"))]
        for (id, name) in [("minimize", "Minimise"), ("maximize", "Maximise"), ("close", "Close")] {
            let button = window.find(child("window-bar", id));
            assert_eq!(button.role(), Some(Role::Button), "{id}");
            assert_eq!(button.label(), Some(name), "{id}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_stopped_engine_s_window_has_its_title_bar_too(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, "[[connection]]\nid = \"x\"\n"));
    decorate_client_side(cx, window);
    wait_until(cx, window, |window, _| window.try_find("engine-failed").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("window-bar").role(), Some(Role::TitleBar));
    })
    .unwrap();
}

/// The title bar's Close is the window's close: asked first, then Gargouille keeps running.
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn the_title_bar_s_close_closes_as_the_window_does(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    decorate_client_side(cx, window);
    wait_until(cx, window, |window, _| window.try_find("window-bar").is_some());

    cx.update_window(window, |_, window, cx| window.click(child("window-bar", "close"), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), Some(window), "asked first, still open");
    let asked = dialog_text(cx, window);
    assert!(asked.contains("Keep Gargouille running?"), "{asked}");
    cx.update_window(window, |_, window, cx| window.click(dialog_action(1), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), None, "the window closed");
    assert!(engine_runs(cx), "Gargouille keeps running");
}

/// With background mode off, the title bar's Close quits, as closing the window does.
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn with_background_mode_off_the_title_bar_s_close_quits(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("notifications.toml"), "version = 1\non_close = \"quit\"\n").unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    decorate_client_side(cx, window);
    wait_until(cx, window, |window, _| window.try_find("window-bar").is_some());

    cx.update_window(window, |_, window, cx| window.click(child("window-bar", "close"), cx))
        .unwrap();
    cx.run_until_parked();
    assert!(!engine_runs(cx), "quitting stops the engine");
}

/// Remembered "keep running": the title bar's Close closes at once, Gargouille still runs.
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn kept_running_the_title_bar_s_close_closes_at_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\non_close = \"keep-running\"\n",
    )
    .unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    decorate_client_side(cx, window);
    wait_until(cx, window, |window, _| window.try_find("window-bar").is_some());

    cx.update_window(window, |_, window, cx| window.click(child("window-bar", "close"), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), None, "the window closed");
    assert!(engine_runs(cx), "Gargouille keeps running");
}

#[gpui_kit::test]
fn quitting_with_nothing_working_quits_at_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    cx.dispatch_action(window, Quit);
    cx.run_until_parked();
    assert!(!engine_runs(cx), "quit");
}

#[gpui_kit::test]
fn quitting_while_an_agent_works_asks_first(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);
    send(cx, window, &workspace, key, "permission-wait");
    permission_request(cx, window, &model);
    let background = background(cx);
    wait_until(cx, window, |_, cx| background.read(cx).working(cx).len() == 1);

    cx.dispatch_action(window, Quit);
    cx.run_until_parked();
    let asked = dialog_text(cx, window);
    assert!(asked.contains("1 agent is working"), "{asked}");
    assert!(asked.contains("Quitting stops it:"), "{asked}");
    assert!(engine_runs(cx), "not before the user says so");

    // Keep running in the background: the window closes, the agent goes on.
    cx.update_window(window, |_, window, cx| window.click(dialog_action(1), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(main_window(cx), None, "the window closed");
    assert!(engine_runs(cx), "still running");

    // From the tray, with no window: it opens to ask.
    cx.update(gargouille::app::background::Background::quit);
    let mut asking = None;
    for _ in 0..500 {
        cx.run_until_parked();
        asking = main_window(cx);
        if asking.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let asking = asking.expect("the window opens to ask");
    wait_until(cx, asking, |window, _| painted(window).contains("1 agent is working"));
    cx.update_window(asking, |_, window, cx| window.click(dialog_action(0), cx))
        .unwrap();
    cx.run_until_parked();
    assert!(!engine_runs(cx), "quit anyway");
}

#[gpui_kit::test]
fn quitting_while_an_agent_works_in_the_background_asks_first(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    // Its turn ends, a watcher still running.
    send(cx, window, &workspace, key, "background-tool");
    tab_says(cx, window, 0, Some("1 in the background"));
    let background = background(cx);
    wait_until(cx, window, |_, cx| background.read(cx).working(cx).len() == 1);

    cx.dispatch_action(window, Quit);
    cx.run_until_parked();
    let asked = dialog_text(cx, window);
    assert!(asked.contains("1 agent is working"), "{asked}");
    assert!(engine_runs(cx), "not before the user says so");
}

/// Starts Gargouille as the system does, at login or not; whether a window opened.
fn start(cx: &mut TestAppContext, setup: Arc<Setup>, at_login: bool) -> bool {
    start_holding(cx, setup, None, at_login)
}

/// [`start`], holding `instance`: it follows the requests of a Gargouille started again.
fn start_holding(
    cx: &mut TestAppContext,
    setup: Arc<Setup>,
    instance: Option<gargouille_platform::instance::Instance>,
    at_login: bool,
) -> bool {
    cx.executor().allow_parking();
    let starting = cx.update(|cx| {
        gargouille::init(cx).expect("the app sets up");
        cx.set_reduce_motion(true);
        gargouille::start(setup, instance, at_login, cx)
    });
    cx.run_until_parked();
    futures::FutureExt::now_or_never(starting)
        .expect("started")
        .expect("starts")
}

/// Gargouille started again (its dock icon clicked): the one running brings its window forward,
/// and keeps running; with its window closed, it opens one.
#[gpui_kit::test]
fn started_again_the_running_one_shows_its_window(cx: &mut TestAppContext) {
    use gargouille_platform::instance::{self, Claim};
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\non_close = \"keep-running\"\n",
    )
    .unwrap();
    let state = dir.0.join("instance");
    let Claim::First(held) = instance::claim(&state).unwrap() else {
        panic!("nothing else holds it")
    };
    assert!(start_holding(cx, setup(&dir, &fake, SOURCES), Some(held), false));
    let window = main_window(cx).expect("the window opened");
    assert!(matches!(instance::claim(&state).unwrap(), Claim::Running));

    // Asked while the window is open (it used to panic, reading `Background` in its update).
    instance::ask_to_open(&state).unwrap();
    let asked_window = wait_asked(cx, &state);
    assert_eq!(asked_window, Some(window), "the same window, forward");

    // Asked with the window closed: one opens.
    assert!(close_window(cx, window), "closes at once");
    assert_eq!(main_window(cx), None);
    instance::ask_to_open(&state).unwrap();
    assert!(wait_asked(cx, &state).is_some(), "a window opened");
}

/// The main window once the Gargouille holding `state` took the request to open it.
fn wait_asked(cx: &mut TestAppContext, state: &std::path::Path) -> Option<AnyWindowHandle> {
    for _ in 0..500 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        if !state.join("open-window.request").exists()
            && let Some(window) = main_window(cx)
        {
            return Some(window);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!state.join("open-window.request").exists(), "the request was taken");
    None
}

#[gpui_kit::test]
fn turning_background_mode_off_asks_nothing_and_forgets_the_grant(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop::default());
    assert!(start(cx, setup_on(&dir, &fake, Arc::clone(&desktop)), false));
    wait_grant(cx);
    assert_eq!(
        *desktop.asked.lock().unwrap(),
        [false],
        "asked at start: closing may keep it running"
    );

    let notices = notices(cx);
    cx.update(|cx| {
        notices.update(cx, |notices, cx| {
            let settings = gargouille::config::notifications::NotificationSettings {
                on_close: gargouille::config::notifications::OnClose::Quit,
                ..notices.settings()
            };
            notices.save(settings, cx);
        });
    });
    settle(cx);
    assert_eq!(
        *desktop.asked.lock().unwrap(),
        [false],
        "nothing asked when it stops running in the background"
    );
    assert!(cx.update(|cx| notices.read(cx).grant().is_none()), "nothing to show");
}

#[gpui_kit::test]
fn an_older_answer_of_the_desktop_never_wins_over_a_newer_one(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop {
        hold_answers: true,
        ..FakeDesktop::default()
    });
    assert!(start(cx, setup_on(&dir, &fake, Arc::clone(&desktop)), false));
    settle(cx);
    let notices = notices(cx);
    cx.update(|cx| {
        notices.update(cx, |notices, cx| {
            let settings = gargouille::config::notifications::NotificationSettings {
                open_at_login: true,
                ..notices.settings()
            };
            notices.save(settings, cx);
        });
    });
    settle(cx);
    assert_eq!(*desktop.asked.lock().unwrap(), [false, true]);
    // The newer answer first, then the older one.
    let mut held = std::mem::take(&mut *desktop.held.lock().unwrap());
    let older = held.remove(0);
    let _ = held.remove(0).send(());
    let grant = wait_grant(cx);
    assert!(grant.at_login);
    let _ = older.send(());
    settle(cx);
    let grant = cx.update(|cx| notices.read(cx).grant().cloned());
    assert!(
        grant.is_some_and(|grant| grant.is_ok_and(|grant| grant.at_login)),
        "the older answer does not overwrite the newer"
    );
}

#[gpui_kit::test]
fn started_at_login_it_opens_no_window_and_keeps_telling(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("notifications.toml"), "version = 1\nopen_at_login = true\n").unwrap();
    let desktop = Arc::new(FakeDesktop::default());
    assert!(
        !start(cx, setup_on(&dir, &fake, Arc::clone(&desktop)), true),
        "no window"
    );
    assert_eq!(main_window(cx), None);
    let grant = wait_grant(cx);
    assert!(grant.background && grant.at_login, "{grant:?}");
    assert_eq!(*desktop.asked.lock().unwrap(), [true], "asked once, to start at login");
    wait_tray(cx, &desktop, |_| true);

    fresh_entry(&fake, 4);
    let background = background(cx);
    cx.update(|cx| background.read(cx).runner().read(cx).engine().unwrap().sync_now());
    wait_posted(cx, 1);
    wait_tray(cx, &desktop, |menu| menu.needs_you);
}

#[gpui_kit::test]
fn started_at_login_without_start_in_the_background_it_opens_its_window(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\nopen_at_login = true\nstart_in_background = false\n",
    )
    .unwrap();
    assert!(start(cx, setup(&dir, &fake, SOURCES), true), "a window");
    assert!(main_window(cx).is_some());
}

#[gpui_kit::test]
fn the_desktop_is_asked_again_when_starting_at_login_changes_and_a_refusal_is_kept(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("notifications.toml"), "version = 1\non_close = \"quit\"\n").unwrap();
    let desktop = Arc::new(FakeDesktop {
        answer: DesktopAnswer::Refuses,
        ..FakeDesktop::default()
    });
    assert!(start(cx, setup_on(&dir, &fake, Arc::clone(&desktop)), false));
    settle(cx);
    assert!(
        desktop.asked.lock().unwrap().is_empty(),
        "nothing runs in the background: not asked"
    );

    let notices = notices(cx);
    cx.update(|cx| {
        notices.update(cx, |notices, cx| {
            let settings = gargouille::config::notifications::NotificationSettings {
                open_at_login: true,
                ..notices.settings()
            };
            notices.save(settings, cx);
        });
    });
    let grant = wait_grant(cx);
    assert_eq!(*desktop.asked.lock().unwrap(), [true]);
    assert!(!grant.background, "refused, and kept to show");
    assert!(
        std::fs::read_to_string(dir.0.join("notifications.toml"))
            .unwrap()
            .contains("open_at_login = true")
    );
}
