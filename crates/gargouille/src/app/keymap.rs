//! The keys of the app's actions and of the pages', and the menu of the platforms that have one.

use gargouille_ui::FocusCommandPalette;
use gpui_kit::{App, KeyBinding, Menu, MenuItem};

use crate::common::actions::{
    CheckForUpdates, CloseTab, NextTab, OpenSettings, PreviousTab, Quit, SearchInbox, ShowAgents, ShowInbox, ShowViews,
    ToggleSidePanel, WORKSPACE,
};
use crate::pages::inbox;
use crate::text;

/// The platform's quit shortcut (`KeyBinding::new` takes no `secondary-` modifier).
#[cfg(target_os = "macos")]
const QUIT_KEYS: &str = "cmd-q";
#[cfg(not(target_os = "macos"))]
const QUIT_KEYS: &str = "ctrl-q";
#[cfg(target_os = "macos")]
const SETTINGS_KEYS: &str = "cmd-,";
#[cfg(not(target_os = "macos"))]
const SETTINGS_KEYS: &str = "ctrl-,";
/// The places' shortcuts, in the rail's order.
#[cfg(target_os = "macos")]
const PLACE_KEYS: [&str; 3] = ["cmd-1", "cmd-2", "cmd-3"];
#[cfg(not(target_os = "macos"))]
const PLACE_KEYS: [&str; 3] = ["ctrl-1", "ctrl-2", "ctrl-3"];
#[cfg(target_os = "macos")]
const CLOSE_TAB_KEYS: &str = "cmd-w";
#[cfg(not(target_os = "macos"))]
const CLOSE_TAB_KEYS: &str = "ctrl-w";
#[cfg(target_os = "macos")]
const SIDE_PANEL_KEYS: &str = "cmd-b";
#[cfg(not(target_os = "macos"))]
const SIDE_PANEL_KEYS: &str = "ctrl-b";
/// The inbox search's shortcut (#809).
#[cfg(target_os = "macos")]
const SEARCH_INBOX_KEYS: &str = "cmd-f";
#[cfg(not(target_os = "macos"))]
const SEARCH_INBOX_KEYS: &str = "ctrl-f";
/// The command palette's shortcuts: the first is the one its field shows.
#[cfg(target_os = "macos")]
const PALETTE_KEYS: [&str; 2] = ["cmd-k", "cmd-shift-p"];
#[cfg(not(target_os = "macos"))]
const PALETTE_KEYS: [&str; 2] = ["ctrl-k", "ctrl-shift-p"];
/// Binds the keys and sets the menu. Once, before the first window.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(QUIT_KEYS, Quit, None),
        KeyBinding::new(SETTINGS_KEYS, OpenSettings, None),
        KeyBinding::new(PLACE_KEYS[0], ShowInbox, Some(WORKSPACE)),
        KeyBinding::new(PLACE_KEYS[1], ShowAgents, Some(WORKSPACE)),
        KeyBinding::new(PLACE_KEYS[2], ShowViews, Some(WORKSPACE)),
        KeyBinding::new("ctrl-tab", NextTab, Some(WORKSPACE)),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some(WORKSPACE)),
        KeyBinding::new(CLOSE_TAB_KEYS, CloseTab, Some(WORKSPACE)),
        KeyBinding::new(SIDE_PANEL_KEYS, ToggleSidePanel, Some(WORKSPACE)),
        KeyBinding::new(SEARCH_INBOX_KEYS, SearchInbox, Some(WORKSPACE)),
        // The second first: of an action's bindings, the last bound is the one shown.
        KeyBinding::new(PALETTE_KEYS[1], FocusCommandPalette, Some(WORKSPACE)),
        KeyBinding::new(PALETTE_KEYS[0], FocusCommandPalette, Some(WORKSPACE)),
        // On the inbox's row selected, as its menu's entries.
        KeyBinding::new("n", inbox::MoveToNeedsMe, Some(inbox::KEY_CONTEXT)),
        KeyBinding::new("l", inbox::MoveToLater, Some(inbox::KEY_CONTEXT)),
        KeyBinding::new("d", inbox::ToggleDone, Some(inbox::KEY_CONTEXT)),
    ]);
    cx.set_menus([Menu {
        name: text("app.name"),
        items: vec![
            MenuItem::action(text("menu.check_for_updates"), CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action(text("menu.settings"), OpenSettings),
            MenuItem::action(text("menu.side_panel"), ToggleSidePanel),
            MenuItem::separator(),
            MenuItem::action(text("menu.quit"), Quit),
        ],
        disabled: false,
    }]);
}
