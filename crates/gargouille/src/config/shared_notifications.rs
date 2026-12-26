//! How Gargouille runs with no window and what it tells the user, shared by what runs in the
//! background, its tray icon and its settings page: `notifications.toml`, one file with one
//! writer; what the desktop allows of it; notifications paused for a while.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gargouille_platform::desktop::Desktop;
use gargouille_platform::login::Grant;
use gpui_kit::{App, AppContext as _, Context, Entity, Global, SharedString, Task};

use crate::common::threads::on_its_thread;
use crate::config::notifications::{NotificationSettings, NotificationsFile};
use crate::text;

/// `notifications.toml`, read once and shared, a pause, and what the desktop allows.
pub struct SharedNotifications {
    file: NotificationsFile,
    desktop: Arc<dyn Desktop>,
    /// Until when what can wait is not told.
    paused_until: Option<Instant>,
    /// The pause's end, told to who shows it.
    pause_over: Option<Task<()>>,
    /// What the desktop allows: running with no window, starting at login. `None` until asked.
    grant: Option<Result<Grant, SharedString>>,
    /// Waiting for the desktop's answer to the last ask.
    asking_desktop: Option<Task<()>>,
}

impl std::fmt::Debug for SharedNotifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedNotifications")
            .field("settings", self.file.settings())
            .field("grant", &self.grant)
            .finish_non_exhaustive()
    }
}

/// The app's [`SharedNotifications`].
struct Installed(Entity<SharedNotifications>);

impl Global for Installed {}

impl SharedNotifications {
    /// Reads `notifications.toml` at `path` and shares it, asking `desktop` to run with no window
    /// when it says to; the one already installed, on its own desktop, when it reads the same
    /// file.
    pub fn install(path: PathBuf, desktop: Arc<dyn Desktop>, cx: &mut App) -> Entity<Self> {
        if let Some(installed) = Self::global(cx)
            && installed.read(cx).file.path() == path
        {
            return installed;
        }
        let shared = cx.new(|cx| {
            let mut shared = Self {
                file: NotificationsFile::load(path),
                desktop,
                paused_until: None,
                pause_over: None,
                grant: None,
                asking_desktop: None,
            };
            if shared.settings().runs_in_background() {
                shared.ask_desktop(cx);
            }
            shared
        });
        cx.set_global(Installed(shared.clone()));
        shared
    }

    /// The installed one, once Gargouille runs.
    fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Installed>().map(|installed| installed.0.clone())
    }

    /// What `notifications.toml` says.
    #[must_use]
    pub fn settings(&self) -> NotificationSettings {
        *self.file.settings()
    }

    /// `notifications.toml` as read: where it is, and why its changes are not written, when they
    /// are not (they hold until Gargouille quits).
    #[must_use]
    pub fn file(&self) -> &NotificationsFile {
        &self.file
    }

    /// Changes what `notifications.toml` says; they hold for this run even when the file cannot
    /// be written, which is logged.
    pub fn save(&mut self, settings: NotificationSettings, cx: &mut Context<Self>) {
        let before = self.settings();
        if let Err(error) = self.file.save(settings) {
            tracing::warn!("cannot write {}: {error}", self.file.path().display());
        }
        // Asked when starting at login changes (on or off: the login item goes too), or when it
        // starts running in the background; not when it stops: nothing is left to allow.
        if before.open_at_login != settings.open_at_login
            || (!before.runs_in_background() && settings.runs_in_background())
        {
            self.ask_desktop(cx);
        }
        if !settings.runs_in_background() {
            self.grant = None;
        }
        cx.notify();
    }

    /// What the desktop allows: running with no window, starting at login; `None` until it
    /// answered, an error when it could not be asked.
    #[must_use]
    pub fn grant(&self) -> Option<&Result<Grant, SharedString>> {
        self.grant.as_ref()
    }

    /// Asks the desktop to let Gargouille run with no window, and to start it at login as
    /// `notifications.toml` says (the Background portal on Linux).
    fn ask_desktop(&mut self, cx: &mut Context<Self>) {
        let at_login = self.settings().open_at_login;
        let asked = on_its_thread(
            "desktop",
            self.desktop
                .run_in_background(at_login, text("background.reason").to_string()),
        );
        let answered = cx.spawn(async move |this, cx| {
            let grant = match asked.await {
                Ok(Ok(grant)) => Ok(grant),
                Ok(Err(error)) => Err(SharedString::from(error)),
                Err(_) => Err(text("background.unasked")),
            };
            match &grant {
                Ok(grant) if !grant.background => {
                    tracing::warn!("the desktop does not let Gargouille run with no window");
                }
                Ok(grant) if grant.at_login != at_login => {
                    tracing::warn!("the desktop did not change starting at login");
                }
                Ok(_) => {}
                Err(error) => tracing::warn!("cannot ask the desktop to run in the background: {error}"),
            }
            let _ = this.update(cx, |this, cx| {
                // Kept to show while Gargouille runs in the background; an error always (removing
                // the login item failed).
                let shown = grant.is_err() || this.settings().runs_in_background();
                this.grant = shown.then_some(grant);
                this.asking_desktop = None;
                cx.notify();
            });
        });
        // One ask at a time: the one before is dropped, so its answer, older, never lands.
        self.asking_desktop = Some(answered);
    }

    /// Gargouille quits: neither the desktop's answer nor the pause's end is waited for.
    pub(crate) fn stop(&mut self) {
        self.asking_desktop = None;
        self.pause_over = None;
    }

    /// Tells nothing that can wait for `how_long` (what the agents ask still shows); `None`
    /// tells again. A pause replaces the one before, its end with it.
    pub fn pause(&mut self, how_long: Option<Duration>, cx: &mut Context<Self>) {
        self.paused_until = how_long.map(|how_long| Instant::now() + how_long);
        self.pause_over = how_long.map(|how_long| {
            // What says it is paused says when it is over.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(how_long).await;
                let _ = this.update(cx, |this, cx| {
                    this.paused_until = None;
                    this.pause_over = None;
                    cx.notify();
                });
            })
        });
        cx.notify();
    }

    /// Whether what can wait is not told now.
    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.paused_until.is_some_and(|until| Instant::now() < until)
    }
}
