//! A page of the settings: the appearance (in `appearance_page`), or the notifications (in
//! `notifications_page`). The others are views of their own (`pages`).

use gargouille_ui::FoundState;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window, div};

use super::components::frame;
use super::{Section, Settings, SettingsPage};
use crate::shared_notifications::SharedNotifications;

/// A page of the settings, drawn from the shared [`Settings`].
pub struct SettingsPageView {
    pub(super) settings: Entity<Settings>,
    page: SettingsPage,
    /// The setting a search found, marked in the page.
    pub(super) found: Entity<FoundState>,
    _settings: Subscription,
    /// The Notifications page follows its settings, a pause, what the desktop allows.
    _notices: Option<Subscription>,
    /// The Appearance page: its selects.
    pub(super) appearance: Option<super::appearance_page::AppearanceSelects>,
}

impl std::fmt::Debug for SettingsPageView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsPageView")
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

impl SettingsPageView {
    /// The page `page` of `settings`, the setting `found` says marked.
    pub fn new(
        settings: Entity<Settings>,
        page: SettingsPage,
        found: Entity<FoundState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&settings, |_, _, cx| cx.notify());
        let notices = (page == SettingsPage::Section(Section::Notifications))
            .then(|| SharedNotifications::global(cx))
            .flatten()
            .map(|notices| cx.observe(&notices, |_, _, cx| cx.notify()));
        let appearance = (page == SettingsPage::Section(Section::Appearance))
            .then(|| super::appearance_page::AppearanceSelects::new(&settings, window, cx));
        Self {
            settings,
            page,
            found,
            _settings: observe,
            _notices: notices,
            appearance,
        }
    }
}

impl Render for SettingsPageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.read(cx);
        let content = match &self.page {
            // Views of their own (`SettingsDialog`).
            SettingsPage::Section(Section::Connections | Section::Providers | Section::Agents)
            | SettingsPage::Connection(_)
            | SettingsPage::Agent(_) => div().into_any_element(),
            SettingsPage::Section(Section::Notifications) => super::notifications_page::notifications(&self.found, cx),
            SettingsPage::Section(Section::Appearance) => self.appearance.as_ref().map_or_else(
                || div().into_any_element(),
                |selects| super::appearance_page::appearance(settings, selects, &self.found, cx),
            ),
        };
        frame(content)
    }
}
