//! The settings' dialog, opened and read.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use super::{click, press, wait_until};

/// The row of `page` in the settings' tree: a section, "connection/<id>" or "agent/<id>".
pub fn settings_row(page: &str) -> gpui_kit::ElementId {
    let page = gpui_kit::SharedString::from(page.to_owned());
    gpui_kit::ElementId::from((gpui_kit::ElementId::from("settings-tree"), page))
}

/// Whether the settings are open.
pub fn settings_shown(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find("settings-tree").is_some()
    })
    .unwrap()
}

/// The page the settings show, by the name at its top.
pub fn settings_title(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find("settings-page-title")
            .and_then(|title| title.label().map(str::to_owned))
    })
    .unwrap()
}

/// Closes the settings, as Escape does.
pub fn close_settings(cx: &mut TestAppContext, window: AnyWindowHandle) {
    press(cx, window, "escape");
    wait_until(cx, window, |window, _| window.try_find("settings-tree").is_none());
}

/// The row of connection `id` in the Connections tab.
pub fn connection_row(id: &str) -> String {
    format!("connection-{id}")
}

/// Opens connection `id`'s tab from its row in the Connections tab.
pub fn open_connection(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    wait_until(cx, window, |window, _| window.try_find(connection_row(id)).is_some());
    click(cx, window, connection_row(id));
    wait_until(cx, window, |window, _| window.try_find("account-row").is_some());
}

/// Opens Settings › Appearance in `window`.
pub fn open_appearance(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "open-settings");
    wait_until(cx, window, |window, _| {
        window.try_find(settings_row("appearance")).is_some()
    });
    click(cx, window, settings_row("appearance"));
    wait_until(cx, window, |window, _| window.try_find("appearance-page").is_some());
}
