//! The Gargouille app: its setup, its commands and its main window.
//!
//! `main.rs` only parses the command line and starts the app; everything else is here, so that
//! tests drive the same code.

use std::sync::Arc;

use gargouille_platform::instance::{self, Instance};
use gargouille_platform::{AppIdentity, Paths};
use gargouille_ui::theme;
use gpui_kit::{AnyWindowHandle, App, Entity, Task};

pub mod app;
mod common;
pub mod config;
pub mod pages;
pub mod parts;
pub mod shell;
pub mod state;

pub use app::source_kinds::source_kinds;
pub use app::workspace::Workspace;
pub use common::actions::{
    CheckForUpdates, CloseTab, NewSession, NextTab, OpenSettings, PreviousTab, Quit, RestartToUpdate, SearchInbox,
    ShowAgents, ShowInbox, ShowViews, ToggleSidePanel,
};
pub(crate) use common::words::text;
pub use config::setup::{Setup, Vault};

use crate::app::background::Background;

rust_i18n::i18n!("locales", fallback = "en");

/// Sets the app up: identity, fonts, gpui-kit, theme, commands and their key bindings.
/// Call once, before the first window.
///
/// # Errors
///
/// When the bundled fonts cannot be loaded.
pub fn init(cx: &mut App) -> anyhow::Result<()> {
    let app = AppIdentity::GARGOUILLE;
    cx.set_app_identity(app.id, app.name);
    theme::register_fonts(cx)?;
    gpui_kit::init(cx);
    // The theme is `settings.toml`'s, set before the first window opens (`SharedSettings`).

    // Quitting is explicit (#99): closing the window may keep Gargouille running in the background.
    cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
    cx.on_action(|_: &Quit, cx| Background::quit(cx));
    cx.on_action(|_: &RestartToUpdate, cx| Background::restart_to_update(cx));
    // Where no window is open to take it (macOS, whose menu stays).
    cx.on_action(|_: &CheckForUpdates, cx| Background::check_for_updates(cx));
    // System notifications are posted by `Background`, window or not, and their clicks come back
    // to it. gpui keeps one handler: this one replaces gpui-kit's, whose notifications reach the
    // system only from a window (the app posts none of those).
    cx.on_system_notification_response(|response, cx| Background::respond(&response, cx));
    app::keymap::init(cx);
    Ok(())
}

/// Claims the state directory for this process: `None` when another Gargouille runs, which is
/// then asked to open its window (a request that cannot be written is logged: this one must not
/// run either way).
///
/// # Errors
///
/// When the home directory cannot be found, or it cannot be told whether another Gargouille runs.
pub fn claim_instance() -> anyhow::Result<Option<Instance>> {
    let paths =
        Paths::detect(&AppIdentity::GARGOUILLE).map_err(|_| anyhow::anyhow!("cannot find the home directory"))?;
    match instance::open_or_ask(paths.state())? {
        instance::Opened::First(instance) => Ok(Some(instance)),
        instance::Opened::Asked(asked) => {
            if let Err(error) = asked {
                tracing::error!("cannot ask the Gargouille running to open its window: {error}");
            }
            Ok(None)
        }
    }
}

/// Starts Gargouille on `setup`: the engine, the main window, and, with `instance`, the requests
/// of a Gargouille started again to open the window. Started at login (`at_login`), it opens no
/// window when `notifications.toml` says to start in the background. Resolves to whether a
/// window opened, or to why the platform could not open one.
pub fn start(
    setup: Arc<Setup>,
    instance: Option<Instance>,
    at_login: bool,
    cx: &mut App,
) -> Task<anyhow::Result<bool>> {
    let background = Background::install(setup, cx);
    if let Some(instance) = instance {
        background.update(cx, |background, cx| background.listen(instance, cx));
    }
    if at_login && background.read(cx).notices().read(cx).settings().start_in_background {
        // No Dock icon while no window is open.
        #[cfg(target_os = "macos")]
        cx.set_activation_policy(gpui_kit::ActivationPolicy::Accessory);
        return Task::ready(Ok(false));
    }
    let opening = Background::show_window(&background, cx);
    cx.spawn(async move |_| opening.await.map(|_| true).map_err(|error| anyhow::anyhow!("{error}")))
}

/// Opens the main window again, or brings it forward: Gargouille opened again (macOS).
pub fn reopen(cx: &mut App) {
    Background::open_window(cx);
}

/// Starts Gargouille on `setup` (its engine starts here, when nothing runs yet) and opens the main
/// window, or brings it forward; when the engine cannot start, the window says why and offers the
/// settings.
///
/// The window opens asynchronously: the task resolves to it once it is open, or to an error when
/// the platform cannot open one.
pub fn open_main_window(setup: Arc<Setup>, cx: &mut App) -> Task<anyhow::Result<(AnyWindowHandle, Entity<Workspace>)>> {
    let background = Background::install(setup, cx);
    let opening = Background::show_window(&background, cx);
    cx.spawn(async move |_| opening.await.map_err(|error| anyhow::anyhow!("{error}")))
}
