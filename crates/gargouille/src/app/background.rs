//! Gargouille while it runs, with its window or without (background mode, #99): the engine and
//! what follows it, the system notifications, the main window opened and closed, quitting.
//!
//! The window is a view over what runs here. Closing it keeps the engine syncing, the agents
//! working and the notifications coming, as `notifications.toml` says (the first close asks); a
//! click on a notification, the tray, or Gargouille started again opens the window anew. Quitting
//! is explicit, and asks first while agents work.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gargouille_engine::Origin;
use gargouille_model::agent::SessionKey;
use gargouille_model::{Care, ItemKey};
use gargouille_platform::instance::Instance;
use gargouille_platform::tray::Tray;
use gargouille_ui::tokens::{Space, Typography, TypographyExt as _};
use gargouille_ui::{Checkbox, Dialog, DialogHandle, Label, open_dialog};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Context, Entity, Global, SharedString, Subscription, SystemNotification,
    SystemNotificationResponse, Task, WeakEntity, Window, WindowId, div,
};

use crate::app::tray::{self, TrayAction};
use crate::app::workspace::{self, Workspace};
use crate::common::threads::on_its_thread;
use crate::config::notifications::{NotificationSettings, OnClose};
use crate::config::shared_notifications::SharedNotifications;
use crate::config::shared_settings::SharedSettings;
use crate::shell::{Place, Shell, version};
use crate::state::{Ask, Bridge, EngineRunner, Interrupt, Updating};
use crate::{Setup, text};

/// How often a running Gargouille looks for another one's request to open its window.
const INSTANCE_POLL: Duration = Duration::from_secs(1);

/// The system notifications whose click is remembered; the oldest go first.
const TOLD_KEPT: usize = 100;

/// The main window opened, or why the platform could not open one.
pub type Opened = Result<(AnyWindowHandle, Entity<Workspace>), SharedString>;

/// What runs while Gargouille does: one per app.
pub struct Background {
    setup: Arc<Setup>,
    /// `notifications.toml`, a pause, what the desktop allows.
    notices: Entity<SharedNotifications>,
    /// The engine, tried again when its files change if it could not start.
    runner: Entity<EngineRunner>,
    /// Following the engine that runs: what interrupts the user, and what the tray's menu says
    /// (the inbox, the sessions, the status).
    follows_bridge: Vec<Subscription>,
    /// The main window, while it is open.
    window: Option<(AnyWindowHandle, WeakEntity<Workspace>)>,
    /// Opening the main window: shared by everything waiting for it.
    opening: Option<futures::future::Shared<Task<Opened>>>,
    /// What a click on each system notification told opens, oldest first.
    told: Vec<(SharedString, Told)>,
    /// The tray icon.
    tray: TrayIcon,
    /// Work started for the user: opening what a notification told, asking before quitting.
    work: Vec<Task<()>>,
    /// Looking for another Gargouille's request to open the window.
    instance: Option<Task<()>>,
    /// The close or quit prompt last asked, open or not.
    prompt: DialogHandle,
    /// Quitting: what runs lets go, nothing opens again.
    quitting: bool,
    /// Quitting to start again, as the version downloaded.
    restarting: bool,
    _quit: Subscription,
    _follows_notices: Subscription,
    _follows_runner: Subscription,
    _window_closed: Subscription,
}

impl std::fmt::Debug for Background {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Background")
            .field("window", &self.window.as_ref().map(|(handle, _)| handle.window_id()))
            .finish_non_exhaustive()
    }
}

/// Gargouille's tray icon: whether there is to be one, and the one there is.
#[derive(Default)]
struct TrayIcon {
    /// `notifications.toml` wanted one when it was last made or taken away.
    wanted: bool,
    /// The desktop shows it now.
    shown: bool,
    /// The icon, while one is wanted and the platform gave it.
    host: Option<TrayHost>,
}

/// The tray icon and what its menu's entries do.
struct TrayHost {
    tray: Box<dyn Tray>,
    actions: HashMap<String, TrayAction>,
    /// What the user chooses in it.
    _chosen: Task<()>,
}

/// What a click on a system notification opens.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Told {
    /// The item's tab.
    Item(ItemKey),
    /// The session asking, on what it asks.
    Session(SessionKey),
}

/// The app's one [`Background`].
struct Installed(Entity<Background>);

impl Global for Installed {}

impl Background {
    /// What runs for `setup`, started now when nothing runs yet; what runs already otherwise. Given
    /// other files (another `Setup`), it is another run: what runs for them replaces it.
    pub fn install(setup: Arc<Setup>, cx: &mut App) -> Entity<Self> {
        if let Some(running) = Self::global(cx)
            && Arc::ptr_eq(&running.read(cx).setup, &setup)
        {
            return running;
        }
        let background = cx.new(|cx| {
            let notices = SharedNotifications::install(setup.notifications.clone(), Arc::clone(&setup.desktop), cx);
            // The tray icon comes and goes with its setting, and its menu says a pause.
            let follows_notices = cx.observe(&notices, |this: &mut Self, _, cx| this.notices_changed(cx));
            let runner = cx.new(|cx| EngineRunner::new(Arc::clone(&setup), cx));
            let follows_runner = cx.observe(&runner, |this: &mut Self, _, cx| this.engine_changed(cx));
            let window_closed = cx.on_window_closed({
                let this: WeakEntity<Self> = cx.weak_entity();
                move |cx, id| {
                    let _ = this.update(cx, |this, cx| this.window_closed(id, cx));
                }
            });
            let settings = SharedSettings::install(setup.settings.clone(), cx);
            Updating::install(&setup.updates, &settings, cx);
            let mut background = Self {
                setup,
                notices,
                runner,
                follows_bridge: Vec::new(),
                window: None,
                opening: None,
                told: Vec::new(),
                tray: TrayIcon::default(),
                work: Vec::new(),
                instance: None,
                prompt: DialogHandle::default(),
                quitting: false,
                restarting: false,
                // However the app quits (the menu, the system, logging out), what runs lets go of
                // the engine, so that it drains what it still has to write.
                _quit: cx.on_app_quit(|this, cx| {
                    this.let_go(cx);
                    async {}
                }),
                _follows_notices: follows_notices,
                _follows_runner: follows_runner,
                _window_closed: window_closed,
            };
            background.engine_changed(cx);
            background.update_tray(cx);
            background
        });
        cx.set_global(Installed(background.clone()));
        background
    }

    /// What runs, once installed.
    #[must_use]
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Installed>().map(|global| global.0.clone())
    }

    /// The engine started after it could not, or was let go of: what interrupts the user and the tray's
    /// menu follow the one that runs.
    fn engine_changed(&mut self, cx: &mut Context<Self>) {
        self.follows_bridge = match self.runner.read(cx).bridge().cloned() {
            Some(bridge) => {
                let (inbox, sessions, status) = {
                    let read = bridge.read(cx);
                    (read.inbox().clone(), read.sessions().clone(), read.status().clone())
                };
                vec![
                    cx.subscribe(&bridge, |this, bridge, interrupt, cx| this.tell(&bridge, interrupt, cx)),
                    cx.observe(&bridge, |this, _, cx| this.refresh_tray(cx)),
                    cx.observe(&inbox, |this, _, cx| this.refresh_tray(cx)),
                    cx.observe(&sessions, |this, _, cx| this.refresh_tray(cx)),
                    cx.observe(&status, |this, _, cx| this.refresh_tray(cx)),
                ]
            }
            None => Vec::new(),
        };
        self.refresh_tray(cx);
    }

    /// The engine: whether it runs, or why it could not start.
    #[must_use]
    pub fn runner(&self) -> &Entity<EngineRunner> {
        &self.runner
    }

    /// The main window, while it is open.
    #[must_use]
    pub fn window(&self) -> Option<AnyWindowHandle> {
        self.window.as_ref().map(|(handle, _)| *handle)
    }

    /// How Gargouille runs with no window and what it tells: `notifications.toml`, a pause, what
    /// the desktop allows.
    #[must_use]
    pub fn notices(&self) -> &Entity<SharedNotifications> {
        &self.notices
    }

    /// The notices changed: the tray icon comes or goes when that is what changed, and its menu
    /// says a pause.
    fn notices_changed(&mut self, cx: &mut Context<Self>) {
        let wanted = self.notices.read(cx).settings().tray;
        if !self.quitting && wanted != self.tray.wanted {
            self.update_tray(cx);
        } else {
            self.refresh_tray(cx);
        }
    }

    /// Shows the tray icon when `notifications.toml` wants one, or takes it away; then what the
    /// desktop shows of it.
    fn update_tray(&mut self, cx: &mut Context<Self>) {
        self.tray.wanted = self.notices.read(cx).settings().tray;
        if !self.tray.wanted {
            self.tray.host = None;
            self.tray.shown = false;
            return;
        }
        if self.tray.host.is_none() {
            let (sender, mut chosen) = futures::channel::mpsc::unbounded();
            let desktop = Arc::clone(&self.setup.desktop);
            let tray = desktop.tray(
                &text("app.name"),
                Box::new(move |id| {
                    let _ = sender.unbounded_send(id);
                }),
            );
            match tray {
                Ok(tray) => {
                    let follow = cx.spawn(async move |this, cx| {
                        while let Some(id) = futures::StreamExt::next(&mut chosen).await {
                            if this.update(cx, |this, cx| this.chosen(id.as_deref(), cx)).is_err() {
                                return;
                            }
                        }
                    });
                    self.tray.host = Some(TrayHost {
                        tray,
                        actions: HashMap::new(),
                        _chosen: follow,
                    });
                    // Whether the desktop shows it: asked off this thread (a bus call on Linux).
                    let shown = on_its_thread("desktop", desktop.tray_shown());
                    let asked = cx.spawn(async move |this, cx| {
                        let shown = shown.await.unwrap_or(false);
                        let _ = this.update(cx, |this, cx| {
                            this.tray.shown = shown && this.tray.host.is_some();
                            cx.notify();
                        });
                    });
                    self.keep(asked);
                }
                Err(error) => {
                    tracing::warn!("no tray icon: {error}");
                    return;
                }
            }
        }
        self.refresh_tray(cx);
    }

    /// The tray's menu says what runs now.
    fn refresh_tray(&mut self, cx: &mut Context<Self>) {
        let paused = self.notices.read(cx).is_paused();
        let Some(host) = &mut self.tray.host else { return };
        let (menu, actions) = match self.runner.read(cx).running() {
            Ok((engine, bridge)) => tray::menu(bridge.read(cx), &engine, paused, cx),
            // No engine: what happened, Open and Quit; nothing of the last one's.
            Err(_) => tray::fallback(&text("engine.failed")),
        };
        host.actions = actions;
        if let Err(error) = host.tray.show(&menu) {
            tracing::warn!("the tray icon: {error}");
        }
    }

    /// The user chose `id` in the tray's menu, or clicked the icon (`None`).
    fn chosen(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        let action = match id {
            None => Some(TrayAction::Open),
            Some(id) => self.tray.host.as_ref().and_then(|host| host.actions.get(id).cloned()),
        };
        let Some(action) = action else { return };
        let engine = self.runner.read(cx).engine().cloned();
        match action {
            TrayAction::Open => cx.defer(Self::open_window),
            TrayAction::Inbox => {
                let this = cx.entity();
                cx.defer(move |cx| {
                    Self::open_on(&this, cx, |shell, _, cx| shell.show(Place::Inbox, cx));
                });
            }
            TrayAction::Sync => {
                if let Some(engine) = engine {
                    engine.sync_now();
                }
            }
            TrayAction::Quit => Self::quit(cx),
            TrayAction::Pause(minutes) => self.notices.update(cx, |notices, cx| {
                notices.pause(Some(Duration::from_secs(minutes * 60)), cx);
            }),
            TrayAction::Resume => self.notices.update(cx, |notices, cx| notices.pause(None, cx)),
            TrayAction::OpenItem(key) => {
                let this = cx.entity();
                cx.defer(move |cx| {
                    Self::open_on(&this, cx, move |shell, window, cx| shell.open_item(key, window, cx));
                });
            }
            TrayAction::Session(session, asking) => {
                let this = cx.entity();
                cx.defer(move |cx| {
                    Self::open_on(&this, cx, move |shell, window, cx| {
                        if asking {
                            shell.open_asking(session, window, cx);
                        } else {
                            shell.open_session(session, window, cx);
                        }
                    });
                });
            }
            TrayAction::Done(key) => {
                if let Some(engine) = engine {
                    self.keep_call(engine.mark_done(key, Origin::Click), cx);
                }
            }
            TrayAction::Later(key) => {
                if let Some(engine) = engine {
                    self.keep_call(engine.move_to(key, Care::Later), cx);
                }
            }
            TrayAction::Browser(url) => cx.open_url(&url),
        }
    }

    /// Waits for an engine call made from the tray; a failure is logged, there may be no window
    /// to show it in. What it changes shows through the bridge.
    fn keep_call(&mut self, call: gargouille_engine::Handle<()>, cx: &mut Context<Self>) {
        let waiting = cx.spawn(async move |_, _| {
            if let Err(error) = call.await {
                tracing::warn!("from the tray: {error}");
            }
        });
        self.keep(waiting);
    }

    /// Opens the window (or brings it forward), then does `act` on its frame.
    fn open_on(
        this: &Entity<Self>,
        cx: &mut App,
        act: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
    ) {
        let opening = Self::show_window(this, cx);
        let opened = cx.spawn(async move |cx| {
            let (handle, workspace) = match opening.await {
                Ok(opened) => opened,
                Err(error) => {
                    tracing::error!("cannot open the window: {error}");
                    return;
                }
            };
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                workspace.update(cx, |workspace, cx| {
                    let Some(shell) = workspace.shell().cloned() else {
                        return;
                    };
                    workspace.close_settings(window, cx);
                    shell.update(cx, |shell, cx| act(shell, window, cx));
                });
            });
        });
        this.update(cx, |this, _| this.keep(opened));
    }

    /// Whether the desktop shows Gargouille's tray icon now.
    #[must_use]
    pub fn tray_shown(&self) -> bool {
        self.tray.shown
    }

    /// Follows another Gargouille's requests to open the window, while `instance` is held.
    pub fn listen(&mut self, instance: Instance, cx: &mut Context<Self>) {
        let instance = Arc::new(instance);
        self.instance = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(INSTANCE_POLL).await;
                // Off this thread: a slow file system never stalls the window.
                let asked = Arc::clone(&instance);
                let asked = cx
                    .background_executor()
                    .spawn(async move { asked.take_request() })
                    .await;
                if this.upgrade().is_none() {
                    return;
                }
                // Not in an update of this entity: opening the window reads it.
                if asked {
                    cx.update(Self::open_window);
                }
            }
        }));
    }

    /// Opens the main window, or brings it forward: what Gargouille opened again, or the tray,
    /// asks for. A failure is logged: there is no window to show it in.
    pub fn open_window(cx: &mut App) {
        let Some(this) = Self::global(cx) else { return };
        let opening = Self::show_window(&this, cx);
        let opened = cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                tracing::error!("cannot open the window: {error}");
            }
        });
        this.update(cx, |this, _| this.keep(opened));
    }

    /// The user asks for a newer version from the app's menu, where the window doesn't handle it
    /// (none is open, or the settings are): in the window, opened or brought forward for it. It
    /// needs no frame, so it is checked while the engine starts or has stopped, and the settings
    /// stay open.
    pub(crate) fn check_for_updates(cx: &mut App) {
        let Some(this) = Self::global(cx) else { return };
        cx.defer(move |cx| {
            let opening = Self::show_window(&this, cx);
            let checking = cx.spawn(async move |cx| match opening.await {
                Ok((handle, _)) => {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.activate_window();
                        version::check(window, cx);
                    });
                }
                Err(error) => tracing::error!("cannot open the window: {error}"),
            });
            this.update(cx, |this, _| this.keep(checking));
        });
    }

    /// Keeps `task` running for the user, with the work still going.
    fn keep(&mut self, task: Task<()>) {
        self.work.retain(|task| !task.is_ready());
        self.work.push(task);
    }

    /// Opens the main window, or brings it forward when it is open. Resolves to it, or to why the
    /// platform could not open one.
    pub fn show_window(this: &Entity<Self>, cx: &mut App) -> Task<Opened> {
        if this.read(cx).quitting {
            return Task::ready(Err(text("background.quitting")));
        }
        let open = this.read(cx).window.clone();
        if let Some((handle, workspace)) = open
            && let Some(workspace) = workspace.upgrade()
            && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            // The app too, when it is not in front.
            cx.activate(true);
            return Task::ready(Ok((handle, workspace)));
        }
        if let Some(opening) = this.read(cx).opening.clone() {
            return cx.spawn(async move |_| opening.await);
        }
        #[cfg(target_os = "macos")]
        {
            cx.set_activation_policy(gpui_kit::ActivationPolicy::Regular);
            cx.activate(true);
        }
        let setup = Arc::clone(&this.read(cx).setup);
        let runner = this.read(cx).runner.clone();
        let window = workspace::open_window(setup, runner, Self::should_close, cx);
        let weak = this.downgrade();
        let opened = cx.spawn(async move |cx| {
            let opened = window.await.map_err(|error| SharedString::from(format!("{error:#}")));
            let _ = weak.update(cx, |this, cx| {
                this.opening = None;
                match &opened {
                    Ok((handle, workspace)) => this.window = Some((*handle, workspace.downgrade())),
                    // Still no window: still no Dock icon.
                    #[cfg(target_os = "macos")]
                    Err(_) if this.window.is_none() => {
                        cx.set_activation_policy(gpui_kit::ActivationPolicy::Accessory);
                    }
                    Err(_) => {}
                }
                let _ = cx;
            });
            opened
        });
        let shared = futures::FutureExt::shared(opened);
        this.update(cx, |this, _| this.opening = Some(shared.clone()));
        cx.spawn(async move |_| shared.await)
    }

    /// The main window closed: Gargouille goes on in the background, or is quitting.
    fn window_closed(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if self.window.as_ref().is_some_and(|(handle, _)| handle.window_id() == id) {
            self.window = None;
            // What it asked is not answered, and asked again in the next one.
            self.prompt = DialogHandle::default();
            // The live items and images open in the window's frame, gone with it.
            crate::app::live::install(None, cx);
            crate::parts::images::install(None, cx);
            // No Dock icon while no window is open.
            #[cfg(target_os = "macos")]
            cx.set_activation_policy(gpui_kit::ActivationPolicy::Accessory);
            cx.notify();
        }
    }

    /// Whether the main window may close now, as the user closes it: closing keeps Gargouille
    /// running, quits it, or asks which, as `notifications.toml` says.
    pub fn should_close(window: &mut Window, cx: &mut App) -> bool {
        let Some(this) = Self::global(cx) else { return true };
        match this.read(cx).notices.read(cx).settings().on_close {
            OnClose::KeepRunning => true,
            OnClose::Ask => {
                ask_on_close(this, window, cx);
                false
            }
            OnClose::Quit => {
                Self::quit(cx);
                false
            }
        }
    }

    /// The sessions whose agent works now: their titles.
    #[must_use]
    pub fn working(&self, cx: &App) -> Vec<SharedString> {
        let Some(bridge) = self.runner.read(cx).bridge() else {
            return Vec::new();
        };
        bridge
            .read(cx)
            .sessions()
            .read(cx)
            .rows()
            .iter()
            .filter(|row| row.working())
            .map(|row| row.title.clone())
            .collect()
    }

    /// Quits, from the menu, the shortcut or the tray: at once, or once the user says so while
    /// agents work (in the window, opened for it).
    pub fn quit(cx: &mut App) {
        // Out of the window's update, where the action or the close comes from: the window is
        // brought forward to ask.
        cx.defer(|cx| Self::leave_or_ask(Leaving::Quit, cx));
    }

    /// Restarts into the version downloaded, as the user asks: at once, or once they say so while
    /// agents work.
    pub fn restart_to_update(cx: &mut App) {
        cx.defer(|cx| Self::leave_or_ask(Leaving::Restart, cx));
    }

    fn leave_or_ask(leaving: Leaving, cx: &mut App) {
        let Some(this) = Self::global(cx) else {
            cx.quit();
            return;
        };
        // Already leaving (a second click, deferred like the first): once is enough. Restarting
        // twice would race two new copies, or one with the installer on Windows.
        if this.read(cx).quitting {
            return;
        }
        let working = this.read(cx).working(cx);
        if working.is_empty() {
            this.update(cx, |this, cx| this.leave(leaving, cx));
            return;
        }
        let opening = Self::show_window(&this, cx);
        let asking = cx.spawn({
            let this = this.downgrade();
            async move |cx| {
                let handle = match opening.await {
                    Ok((handle, _)) => handle,
                    Err(error) => {
                        tracing::error!("cannot open the window to ask before quitting: {error}");
                        return;
                    }
                };
                let _ = handle.update(cx, |_, window, cx| {
                    window.activate_window();
                    ask_before_leaving(this, leaving, &working, window, cx);
                });
            }
        });
        this.update(cx, |this, _| this.keep(asking));
    }

    fn leave(&mut self, leaving: Leaving, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        match leaving {
            Leaving::Quit => self.quit_now(cx),
            Leaving::Restart => self.restart_now(cx),
        }
    }

    /// Stops the engine and starts the app again as the version downloaded: installed meanwhile, or
    /// by its installer once the app has quit, which starts it.
    fn restart_now(&mut self, cx: &mut Context<Self>) {
        self.restarting = true;
        // Read before letting go, which leaves it to `main`.
        let by_its_installer = match Updating::global(cx) {
            Updating::Itself(state) => state.read(cx).waits_for_quitting(),
            Updating::Blocked(_) | Updating::Command(_) | Updating::Nobody => false,
        };
        self.let_go(cx);
        if by_its_installer {
            cx.quit();
        } else {
            cx.restart();
        }
    }

    /// Stops the engine and quits.
    pub fn quit_now(&mut self, cx: &mut Context<Self>) {
        self.let_go(cx);
        cx.quit();
    }

    /// Quitting: lets go of the engine (in the globals too) so it drains, of the lock another
    /// Gargouille started would find, and of the work in flight; nothing opens again.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        self.quitting = true;
        if let Updating::Itself(state) = Updating::global(cx) {
            let (after, again) = (self.setup.after_quitting.clone(), self.restarting);
            state.update(cx, |state, _| state.leave_to(&after, again));
        }
        self.runner
            .update(cx, |runner, cx| runner.close(text("background.quitting"), cx));
        crate::app::live::install(None, cx);
        crate::parts::images::install(None, cx);
        self.instance = None;
        self.opening = None;
        self.tray.host = None;
        self.notices.update(cx, |notices, _| notices.stop());
        self.work.clear();
        cx.notify();
    }

    /// Whether a close or quit prompt shows now: a second one is not stacked on it.
    fn prompting(&self) -> bool {
        self.prompt.is_open()
    }

    /// Tells the user about something that needs them, in the system's notification center,
    /// unless they are in the window, where the inbox, the sessions and the title show it already.
    /// A click opens the window on it.
    fn tell(&mut self, bridge: &Entity<Bridge>, interrupt: &Interrupt, cx: &mut Context<Self>) {
        if self.in_the_window(cx) {
            return;
        }
        // Paused, what can wait does; what an agent asks does not.
        if matches!(interrupt, Interrupt::Item { .. }) && self.notices.read(cx).is_paused() {
            return;
        }
        let (tag, title, body, told): (SharedString, SharedString, String, Told) = match interrupt {
            Interrupt::Item { key, title } => (
                format!("gargouille-item-{key}").into(),
                text("notification.needs_you"),
                title.to_string(),
                Told::Item(key.clone()),
            ),
            Interrupt::Asks {
                session,
                request,
                ask,
                what,
            } => {
                let name = bridge
                    .read(cx)
                    .sessions()
                    .read(cx)
                    .rows()
                    .iter()
                    .find(|row| row.key == *session)
                    .map_or_else(
                        || rust_i18n::t!("session.title.untitled", number = session.0).into_owned(),
                        |row| row.title.to_string(),
                    );
                let title = match ask {
                    Ask::Permission => text("notification.permission"),
                    Ask::Question => text("notification.question"),
                };
                let body = if what.is_empty() {
                    name
                } else {
                    rust_i18n::t!("notification.asks", session = name, what = what).into_owned()
                };
                (
                    format!("gargouille-request-{}", request.0).into(),
                    title,
                    body,
                    Told::Session(*session),
                )
            }
        };
        self.told.retain(|(kept, _)| *kept != tag);
        self.told.push((tag.clone(), told));
        if self.told.len() > TOLD_KEPT {
            let overflow = self.told.len() - TOLD_KEPT;
            self.told.drain(..overflow);
        }
        cx.show_system_notification(SystemNotification {
            tag,
            title,
            // Plain text: some notification daemons read markup in the body.
            body: escape_markup(&body).into(),
            actions: Vec::new(),
        });
    }

    /// Whether the user is in the main window now.
    fn in_the_window(&self, cx: &mut App) -> bool {
        self.window
            .as_ref()
            .and_then(|(handle, _)| handle.update(cx, |_, window, _| window.is_window_active()).ok())
            .unwrap_or(false)
    }

    /// The user clicked a system notification: the window comes forward (opened if it was
    /// closed), on what it told.
    pub fn respond(response: &SystemNotificationResponse, cx: &mut App) {
        // Platforms usually remove a clicked notification themselves; some keep it.
        drop(cx.dismiss_system_notification(&response.tag));
        let Some(this) = Self::global(cx) else { return };
        let told = this
            .read(cx)
            .told
            .iter()
            .find(|(tag, _)| *tag == response.tag)
            .map(|(_, told)| told.clone());
        cx.activate(true);
        Self::open_on(&this, cx, move |shell, window, cx| match told {
            Some(Told::Item(key)) => shell.open_item(key, window, cx),
            Some(Told::Session(session)) => shell.open_asking(session, window, cx),
            None => {}
        });
    }
}

/// `text` safe in a notification body, which some daemons read as markup.
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The first close: keep running, or quit? Remembered unless the user unticks it.
fn ask_on_close(this: Entity<Background>, window: &mut Window, cx: &mut App) {
    if this.read(cx).prompting() {
        return;
    }
    let asking = this.clone();
    let remember = Rc::new(std::cell::Cell::new(true));
    let description = if this.read(cx).tray_shown() {
        text("background.close.tray")
    } else {
        text("background.close.no_tray")
    };
    let prompt = open_dialog(window, cx, move |_, _| {
        let (body, quit, keep) = (Rc::clone(&remember), Rc::clone(&remember), Rc::clone(&remember));
        let (quitting, keeping) = (this.downgrade(), this.downgrade());
        Dialog::new(text("background.close.title"))
            .description(description.clone())
            .body(move |_, _| {
                let checked = body.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(Space::Xs)
                    .child(
                        Checkbox::new("close-remember", text("background.close.remember"))
                            .checked(body.get())
                            .on_change(move |checked_now, window, _| {
                                checked.set(*checked_now);
                                window.refresh();
                            }),
                    )
                    .child(
                        Label::secondary(text("background.close.where"))
                            .id("close-where")
                            .typography(Typography::Sm),
                    )
                    .into_any_element()
            })
            .action(text("background.close.quit"), false, move |_, _, cx| {
                if quit.get() {
                    remember_on_close(&quitting, OnClose::Quit, cx);
                }
                Background::quit(cx);
            })
            .action(text("background.close.keep"), true, move |_, window, cx| {
                if keep.get() {
                    remember_on_close(&keeping, OnClose::KeepRunning, cx);
                }
                window.remove_window();
            })
    });
    asking.update(cx, |this, _| this.prompt = prompt);
}

/// Writes what closing does from now on.
fn remember_on_close(this: &WeakEntity<Background>, on_close: OnClose, cx: &mut App) {
    let Some(this) = this.upgrade() else { return };
    let notices = this.read(cx).notices.clone();
    notices.update(cx, |notices, cx| {
        let settings = NotificationSettings {
            on_close,
            ..notices.settings()
        };
        notices.save(settings, cx);
    });
}

/// How the app ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaving {
    Quit,
    /// To start again, as the version downloaded.
    Restart,
}

impl Leaving {
    /// Where the words asking first are.
    fn words(self) -> &'static str {
        match self {
            Self::Quit => "background.quit",
            Self::Restart => "background.restart",
        }
    }
}

/// Quitting stops the agents working: quit anyway, or keep running in the background? The same of a
/// restart, or later.
fn ask_before_leaving(
    this: WeakEntity<Background>,
    leaving: Leaving,
    working: &[SharedString],
    window: &mut Window,
    cx: &mut App,
) {
    let Some(background) = this.upgrade() else { return };
    if background.read(cx).prompting() {
        return;
    }
    let count = working.len();
    let names = quoted_list(working);
    let words = leaving.words();
    let (title, description) = if count == 1 {
        (
            text(&format!("{words}.title.one")),
            rust_i18n::t!(format!("{words}.description.one"), names = names).into_owned(),
        )
    } else {
        (
            rust_i18n::t!(format!("{words}.title.other"), count = count)
                .into_owned()
                .into(),
            rust_i18n::t!(format!("{words}.description.other"), names = names).into_owned(),
        )
    };
    let description: SharedString = description.into();
    let prompt = open_dialog(window, cx, move |_, _| {
        let this = this.clone();
        let dialog = Dialog::new(title.clone()).description(description.clone());
        let leave = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.leave(leaving, cx));
        };
        match leaving {
            Leaving::Quit => dialog.action(text("background.quit.anyway"), false, leave).action(
                text("background.quit.keep"),
                true,
                |_, window, _| window.remove_window(),
            ),
            // As quitting: what stops the agents is not what Enter does.
            Leaving::Restart => dialog.action(text("background.restart.now"), false, leave).action(
                text("background.restart.later"),
                true,
                |_, _, _| {},
            ),
        }
    });
    background.update(cx, |background, _| background.prompt = prompt);
}

/// `“A”`, `“A” and “B”`, `“A”, “B” and “C”`.
fn quoted_list(titles: &[SharedString]) -> String {
    let quoted: Vec<String> = titles
        .iter()
        .map(|title| rust_i18n::t!("background.quoted", title = title).into_owned())
        .collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => rust_i18n::t!("background.and", rest = rest.join(", "), last = last).into_owned(),
    }
}
