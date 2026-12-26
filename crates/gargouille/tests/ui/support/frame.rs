//! What the frame shows: its places, its tabs, the margin.

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, Window};

use super::{child, wait_until};

/// The open tabs, in order: their names, and whether each is the active one.
pub fn tabs(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, bool)> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::Tab)
            .into_iter()
            .map(|tab| (tab.label().unwrap_or_default().to_owned(), tab.selected() == Some(true)))
            .collect()
    })
    .unwrap()
}

/// The place shown: the rail's selected entry.
pub fn place(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        ["place-inbox", "place-agents", "place-views"]
            .into_iter()
            .filter(|id| window.find(*id).selected() == Some(true))
            .map(str::to_owned)
            .collect()
    })
    .unwrap()
}

/// Whether the side panel `panel` is shown, as last drawn: no frame is forced, so what changed
/// shows only if it asked for a redraw.
pub fn panel_shown(cx: &mut TestAppContext, window: AnyWindowHandle, panel: &'static str) -> bool {
    cx.run_until_parked();
    cx.update_window(window, |_, window, _| window.try_find(panel).is_some())
        .unwrap()
}

/// No place selected in the rail (`assert!(….is_empty())` is clippy's `assert_is_empty`).
pub const NO_PLACE: [&str; 0] = [];

/// The place selected in the rail, as drawn.
pub fn rail_selected(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        ["place-inbox", "place-agents", "place-views"]
            .into_iter()
            .filter(|id| window.find(*id).selected() == Some(true))
            .map(str::to_owned)
            .collect()
    })
    .unwrap()
}

/// What the open tab `index` says of its agent, the frame drawn: its status after its name, and
/// whether its dot shows.
pub fn tab_status(cx: &mut TestAppContext, window: AnyWindowHandle, index: usize) -> (Option<String>, bool) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let said = window
            .find(format!("tabs-tab-{index}"))
            .description()
            .map(str::to_owned);
        (said, window.try_find(format!("tabs-status-{index}")).is_some())
    })
    .unwrap()
}

/// Waits until the open tab `index` says `said` of its agent, its dot shown with it.
pub fn tab_says(cx: &mut TestAppContext, window: AnyWindowHandle, index: usize, said: Option<&str>) {
    wait_until(cx, window, |window, _| {
        window
            .try_find(format!("tabs-tab-{index}"))
            .is_some_and(|tab| tab.description() == said)
    });
    assert_eq!(
        tab_status(cx, window, index),
        (said.map(str::to_owned), said.is_some()),
        "the dot shows with the status"
    );
}

/// The page's margin.
pub fn margin() -> gpui_kit::ElementId {
    child("document", "margin")
}

/// Whether `id` is drawn in the page's margin.
pub fn in_margin(window: &Window, id: &gpui_kit::ElementId) -> bool {
    let margin = margin();
    window
        .elements()
        .iter()
        .any(|element| element.path().contains(&margin) && element.path().last() == Some(id))
}

/// The tabs' labels, as last drawn.
pub fn tabs_now(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::Tab)
        .into_iter()
        .filter_map(|tab| tab.label().map(str::to_owned))
        .collect()
}
