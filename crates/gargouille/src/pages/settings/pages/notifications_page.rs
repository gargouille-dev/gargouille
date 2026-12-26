//! The Notifications page, as round 8 chose it ("Notifications A"): what Gargouille does in the
//! background, each a row with its switch, and pausing notifications. What the desktop refused
//! shows under them.

use std::time::Duration;

use gargouille_ui::tokens::ControlSize;
use gargouille_ui::{Button, DropdownMenu, FoundState, Item, ItemGroup, Menu, MenuItem, Switch};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use crate::config::notifications::{NotificationSettings, OnClose};
use crate::config::shared_notifications::SharedNotifications;
use crate::pages::settings::components::{eid, file_refused, form_section, frame, page, surface, warning};
use crate::pages::settings::setting::Setting;
use crate::text;

const KEEP_RUNNING: Setting = Setting::new(
    "notifications-keep_running",
    "settings.notifications.keep_running",
    "settings.notifications.keep_running.words",
);
const OPEN_AT_LOGIN: Setting = Setting::new(
    "notifications-open_at_login",
    "settings.notifications.open_at_login",
    "settings.notifications.open_at_login.words",
);
const START_IN_BACKGROUND: Setting = Setting::new(
    "notifications-start_in_background",
    "settings.notifications.start_in_background",
    "settings.notifications.start_in_background.words",
);
const TRAY: Setting = Setting::new(
    "notifications-tray",
    "settings.notifications.tray",
    "settings.notifications.tray.words",
);
const PAUSE: Setting = Setting::new(
    "notifications-pause",
    "settings.notifications.pause",
    "settings.notifications.pause.words",
);

/// The page's settings, in its order.
pub(in crate::pages::settings) const SETTINGS: [Setting; 5] =
    [KEEP_RUNNING, OPEN_AT_LOGIN, START_IN_BACKGROUND, TRAY, PAUSE];

/// `setting`'s row, `row`: a switch `id` that changes the settings as `change` does.
fn switch_row(
    setting: Setting,
    row: Item,
    id: &'static str,
    notices: &Entity<SharedNotifications>,
    on: bool,
    enabled: bool,
    change: impl Fn(NotificationSettings, bool) -> NotificationSettings + 'static,
) -> Item {
    let notices = notices.clone();
    row.action(
        Switch::new(eid("notifications-switch", id), setting.title())
            .label_hidden(true)
            .checked(on)
            .disabled(!enabled)
            .on_change(move |on, _, cx| {
                notices.update(cx, |notices, cx| {
                    let settings = change(notices.settings(), *on);
                    notices.save(settings, cx);
                });
            }),
    )
}

/// The Notifications page.
pub(in crate::pages::settings) struct NotificationsPage {
    /// `notifications.toml`, a pause, and what the desktop allows.
    notices: Entity<SharedNotifications>,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: Subscription,
}

impl NotificationsPage {
    /// The page of what `notices` say, the setting `found` says marked.
    pub(in crate::pages::settings) fn new(
        notices: Entity<SharedNotifications>,
        found: Entity<FoundState>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _changes: cx.observe(&notices, |_, _, cx| cx.notify()),
            notices,
            found,
        }
    }
}

impl Render for NotificationsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (notices, found) = (&self.notices, &self.found);
        let refused = file_refused("notifications-file-refused", notices.read(cx).file());
        frame(page(
            "notifications-page",
            text("settings.section.notifications"),
            found,
            refused.into_iter().chain([
                background_section(notices, found, cx),
                delivery_section(notices, found, cx),
            ]),
        ))
    }
}

/// What Gargouille does with no window, each with its switch; under them, what the desktop refused.
fn background_section(notices: &Entity<SharedNotifications>, found: &Entity<FoundState>, cx: &App) -> AnyElement {
    let settings = notices.read(cx).settings();
    let rows = ItemGroup::new("background-rows", text("settings.notifications.background"))
        .item(switch_row(
            KEEP_RUNNING,
            // macOS says Cmd+Q, and the menu bar.
            KEEP_RUNNING.row(found).description(text(if cfg!(target_os = "macos") {
                "settings.notifications.keep_running.description_mac"
            } else {
                "settings.notifications.keep_running.description"
            })),
            "keep_running",
            notices,
            settings.keeps_running(),
            true,
            |settings, on| NotificationSettings {
                on_close: if on { OnClose::KeepRunning } else { OnClose::Quit },
                ..settings
            },
        ))
        .item(switch_row(
            OPEN_AT_LOGIN,
            OPEN_AT_LOGIN.row(found),
            "open_at_login",
            notices,
            settings.open_at_login,
            true,
            |settings, on| NotificationSettings {
                open_at_login: on,
                ..settings
            },
        ))
        .item(switch_row(
            START_IN_BACKGROUND,
            START_IN_BACKGROUND
                .row(found)
                .description(text("settings.notifications.start_in_background.description")),
            "start_in_background",
            notices,
            settings.start_in_background,
            settings.open_at_login,
            |settings, on| NotificationSettings {
                start_in_background: on,
                ..settings
            },
        ))
        .item(switch_row(
            TRAY,
            TRAY.row(found)
                .description(text("settings.notifications.tray.description")),
            "tray",
            notices,
            settings.tray,
            true,
            |settings, on| NotificationSettings { tray: on, ..settings },
        ));
    let mut in_background = div()
        .flex()
        .flex_col()
        .gap(gargouille_ui::tokens::Space::Sm)
        .child(surface(
            "background",
            text("settings.notifications.background"),
            rows,
            cx,
        ));
    if let Some(refused) = refusal(notices.read(cx), settings) {
        in_background = in_background.child(warning("background-refused", refused));
    }
    form_section("background", text("settings.notifications.background"), in_background)
}

/// Whether what can wait is told.
fn delivery_section(notices: &Entity<SharedNotifications>, found: &Entity<FoundState>, cx: &App) -> AnyElement {
    let label = text("settings.notifications.delivery");
    let rows =
        ItemGroup::new("delivery-rows", label.clone()).item(pause_row(notices, notices.read(cx).is_paused(), found));
    form_section("delivery", label.clone(), surface("delivery", label, rows, cx))
}

/// Pausing notifications: what is paused, and a menu to pause or resume.
fn pause_row(notices: &Entity<SharedNotifications>, paused: bool, found: &Entity<FoundState>) -> Item {
    let notices = notices.clone();
    let pause = DropdownMenu::new(
        Button::new(
            "notifications-pause-value",
            if paused {
                text("settings.notifications.paused")
            } else {
                text("settings.notifications.not_paused")
            },
        )
        .size(ControlSize::Sm),
        move |_, _| {
            let pause = |label: &str, how_long: Option<Duration>| {
                let notices = notices.clone();
                MenuItem::new(text(label)).on_click(move |_, _, cx| {
                    notices.update(cx, |notices, cx| notices.pause(how_long, cx));
                })
            };
            let menu = Menu::new()
                .item(pause("tray.pause.hour", Some(Duration::from_hours(1))))
                .item(pause("tray.pause.hours", Some(Duration::from_hours(8))));
            if paused {
                menu.item(pause("tray.resume", None))
            } else {
                menu
            }
        },
    );
    PAUSE
        .row(found)
        .description(text("settings.notifications.pause.description"))
        .action(pause)
}

/// What the desktop did not allow, as the page says it: nothing when it allowed what was asked,
/// or was not asked yet.
fn refusal(notices: &SharedNotifications, settings: NotificationSettings) -> Option<SharedString> {
    match notices.grant()? {
        Err(error) => Some(
            rust_i18n::t!("settings.notifications.unasked", error = error)
                .into_owned()
                .into(),
        ),
        Ok(grant) if !grant.background && settings.runs_in_background() => Some(text("settings.notifications.refused")),
        Ok(grant) if settings.open_at_login && !grant.at_login => Some(text("settings.notifications.no_login")),
        Ok(_) => None,
    }
}
