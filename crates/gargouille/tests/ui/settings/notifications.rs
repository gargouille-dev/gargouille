//! Settings › Notifications.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use super::warned;
use crate::support::{
    DesktopAnswer, Fake, FakeDesktop, SOURCES, TempDir, click, labels, menu_items, notices, open, painted, said_by,
    settings_row, settle, setup, setup_on, wait_grant, wait_tray, wait_until,
};

/// Opens Settings › Notifications in `window`.
fn open_notifications(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "open-settings");
    wait_until(cx, window, |window, _| {
        window.try_find(settings_row("notifications")).is_some()
    });
    click(cx, window, settings_row("notifications"));
    wait_until(cx, window, |window, _| window.try_find("notifications-page").is_some());
}

/// The switch `id` of the Notifications page: whether it is on, whether it can be changed.
fn switch(window: &Window, id: &str) -> (bool, bool) {
    let switch = window.find(format!("notifications-switch-{id}"));
    (switch.checked() == Some(true), switch.disabled() != Some(true))
}

#[gpui_kit::test]
fn the_notifications_page_switches_background_mode_login_and_the_tray(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop::default());
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_notifications(cx, window);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("notifications-page").role(), Some(Role::Region));
        assert_eq!(
            window.find("notifications-switch-keep_running").label(),
            Some("Keep running when the window is closed")
        );
        assert_eq!(switch(window, "keep_running"), (true, true), "asking first shows on");
        assert_eq!(switch(window, "open_at_login"), (false, true), "opt-in");
        assert_eq!(
            switch(window, "start_in_background"),
            (true, false),
            "only with open at login"
        );
        assert_eq!(switch(window, "tray"), (true, true));
    })
    .unwrap();
    wait_tray(cx, &desktop, |_| true);

    // Background mode off: closing quits.
    click(cx, window, "notifications-switch-keep_running");
    let written = || std::fs::read_to_string(dir.0.join("notifications.toml")).unwrap_or_default();
    assert!(written().contains("on_close = \"quit\""), "{}", written());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(switch(window, "keep_running"), (false, true));
    })
    .unwrap();

    // Open at login: the desktop is asked, and start in the background can be changed.
    click(cx, window, "notifications-switch-open_at_login");
    wait_grant(cx);
    assert_eq!(
        desktop.asked.lock().unwrap().last(),
        Some(&true),
        "asked at start, when background mode went off, then to start at login"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(switch(window, "start_in_background"), (true, true));
        assert!(!painted(window).contains("Your desktop"), "allowed");
    })
    .unwrap();

    // No tray icon.
    click(cx, window, "notifications-switch-tray");
    assert!(desktop.menu().is_none(), "the icon went");
    assert!(written().contains("tray = false"), "{}", written());
}

#[gpui_kit::test]
fn the_notifications_page_says_what_the_desktop_refused(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop {
        answer: DesktopAnswer::Refuses,
        ..FakeDesktop::default()
    });
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    assert!(!wait_grant(cx).background);
    open_notifications(cx, window);
    wait_until(cx, window, |window, _| {
        said_by(window, "background-refused")
            .is_some_and(|said| said.starts_with("Your desktop does not let Gargouille run with its window closed"))
    });
}

/// Changes what `notifications.toml` says, as the page's switches do.
fn change_notifications(
    cx: &mut TestAppContext,
    change: impl FnOnce(
        gargouille::config::notifications::NotificationSettings,
    ) -> gargouille::config::notifications::NotificationSettings,
) {
    let notices = notices(cx);
    cx.update(|cx| {
        notices.update(cx, |notices, cx| {
            let settings = change(notices.settings());
            notices.save(settings, cx);
        });
    });
    settle(cx);
}

#[gpui_kit::test]
fn a_desktop_that_could_not_be_asked_is_said_while_it_matters(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let desktop = Arc::new(FakeDesktop {
        answer: DesktopAnswer::Unreachable,
        ..FakeDesktop::default()
    });
    let window = open(cx, setup_on(&dir, &fake, Arc::clone(&desktop)));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    settle(cx);
    open_notifications(cx, window);
    assert!(
        warned(cx, window, "background-refused").is_some_and(|said| said.contains("no portal")),
        "asked at start, for background mode"
    );

    // Nothing runs in the background any more: nothing to say.
    change_notifications(cx, |settings| gargouille::config::notifications::NotificationSettings {
        on_close: gargouille::config::notifications::OnClose::Quit,
        ..settings
    });
    assert_eq!(warned(cx, window, "background-refused"), None);

    // Starting at login, then not: removing the login item failed, which is said.
    change_notifications(cx, |settings| gargouille::config::notifications::NotificationSettings {
        open_at_login: true,
        ..settings
    });
    change_notifications(cx, |settings| gargouille::config::notifications::NotificationSettings {
        open_at_login: false,
        ..settings
    });
    assert!(warned(cx, window, "background-refused").is_some_and(|said| said.contains("no portal")));
}

#[gpui_kit::test]
fn a_notifications_file_this_version_may_not_change_is_said(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("notifications.toml"), "version = 2\n").unwrap();
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_notifications(cx, window);
    let said = warned(cx, window, "notifications-file-refused").expect("a warning");
    let path = dir.0.join("notifications.toml").display().to_string();
    assert!(said.contains(&path), "the file, where it is: {said}");
    assert!(said.contains("newer Gargouille"), "why: {said}");
    assert!(said.contains("until Gargouille quits"), "{said}");
}

#[gpui_kit::test]
fn a_pause_ends_when_its_time_is_up(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let notices = notices(cx);
    cx.update(|cx| {
        notices.update(cx, |notices, cx| {
            notices.pause(Some(Duration::from_secs(3600)), cx);
        });
    });
    assert!(cx.update(|cx| notices.read(cx).is_paused()));
    cx.executor().advance_clock(Duration::from_secs(3601));
    cx.run_until_parked();
    assert!(!cx.update(|cx| notices.read(cx).is_paused()), "over");
}

#[gpui_kit::test]
fn sharing_the_notifications_twice_keeps_the_first(cx: &mut TestAppContext) {
    // The desktop answers from its own thread, in real time.
    cx.executor().allow_parking();
    let dir = TempDir::new();
    let desktop = Arc::new(FakeDesktop::default());
    let asked = Arc::clone(&desktop.asked);
    std::fs::write(
        dir.0.join("notifications.toml"),
        "version = 1\ntray = true\nopen_at_login = true\n",
    )
    .unwrap();
    let install = |file: &str, cx: &mut TestAppContext| {
        let (path, desktop) = (dir.0.join(file), Arc::clone(&desktop));
        cx.update(|cx| gargouille::config::shared_notifications::SharedNotifications::install(path, desktop, cx))
    };
    let first = install("notifications.toml", cx);
    let asks = asked.lock().unwrap().len();
    assert_eq!(asks, 1, "asked once");
    assert_eq!(
        install("notifications.toml", cx),
        first,
        "the same file, the same entity"
    );
    assert_eq!(asked.lock().unwrap().len(), asks, "the desktop is not asked again");
    assert_ne!(install("other.toml", cx), first, "another file");
}

#[gpui_kit::test]
fn notifications_are_paused_from_the_page(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_notifications(cx, window);
    let items = menu_items(cx, window, "notifications-pause-value");
    assert_eq!(labels(&items), ["For 1 hour", "For 8 hours"]);
    click(cx, window, items[0].1.clone());
    let notices = notices(cx);
    assert!(cx.update(|cx| notices.read(cx).is_paused()));
    wait_until(cx, window, |window, _| {
        window.find("notifications-pause-value").label() == Some("Paused")
    });
    let items = menu_items(cx, window, "notifications-pause-value");
    assert_eq!(labels(&items), ["For 1 hour", "For 8 hours", "Resume notifications"]);
    click(cx, window, items[2].1.clone());
    assert!(!cx.update(|cx| notices.read(cx).is_paused()));
}
