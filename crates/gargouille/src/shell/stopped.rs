//! The frame when the engine could not start: why, and the settings, which may fix it.

use gargouille_ui::{AppFrame, Button, ButtonVariant, Empty, IconName, Island};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Role, SharedString, Subscription, TestSupportExt as _, Window, div};

use super::WindowChrome;
use crate::common::actions::OpenSettings;
use crate::text;

/// The frame of an engine that could not start: why, in the centre, and what opens the settings.
pub struct Stopped {
    error: SharedString,
    /// The title bar, the window's.
    chrome: Entity<WindowChrome>,
    _titled: Subscription,
}

impl std::fmt::Debug for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stopped")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl Stopped {
    /// The frame saying `error`, in the window of `chrome`.
    pub fn new(error: SharedString, chrome: Entity<WindowChrome>, cx: &mut Context<Self>) -> Self {
        let titled = cx.observe(&chrome, |_, _, cx| cx.notify());
        Self {
            error,
            chrome,
            _titled: titled,
        }
    }
}

impl Render for Stopped {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failed = Empty::new("engine-failed", IconName::CircleAlert, text("engine.failed"))
            .description(self.error.clone())
            .action(
                Button::new("engine-failed-settings", text("settings.title"))
                    .variant(ButtonVariant::Primary)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx)),
            );
        let center = div()
            .id("center")
            .test_support()
            .role(Role::Main)
            .aria_label(text("engine.failed"))
            .size_full()
            .child(
                Island::new("document", text("engine.failed"))
                    .size_full()
                    .child(div().flex_1().min_h_0().flex().child(failed)),
            );
        AppFrame::new("window")
            .label(text("app.name"))
            .title_bar(self.chrome.read(cx).title_bar(cx))
            .center(center)
    }
}
