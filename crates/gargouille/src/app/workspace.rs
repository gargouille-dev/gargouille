//! The main window's content: the frame of the engine that runs, or why none does; the settings
//! over it, and how the user leaves the window (`ui.toml`).

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gargouille_engine::Engine;
use gargouille_platform::AppIdentity;
use gargouille_ui::{
    AlertVariant, AppFrame, FocusCommandPalette, Notification, SidePanelWidth, TitleBar, push_notification,
    tokens::Width,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, Rems, Subscription, Task, Window, WindowOptions, div,
};

use crate::app::live;
use crate::common::actions::{
    CheckForUpdates, CloseTab, NewSession, NextTab, OpenSettings, PreviousTab, SearchInbox, ShowAgents, ShowInbox,
    ShowViews, ToggleSidePanel, WORKSPACE,
};
use crate::config::app_settings::Appearance;
use crate::config::open_tabs::OpenTabs;
use crate::config::shared_notifications::SharedNotifications;
use crate::config::shared_settings::SharedSettings;
use crate::config::ui_state::{BriefsOffDismissed, UiState, UiStateFile};
use crate::pages::inbox::InboxView;
use crate::pages::settings::{SettingsDialog, SettingsPage, Stores};
use crate::parts::images;
use crate::shell::{
    MayClose, Place, Shell, SidePanelCollapsed, Stopped, TabsChanged, WindowChrome, page_least_width, version,
};
use crate::state::{AgentsStore, Bridge, ConnectionsStore, EngineFilesChanged, EngineRunner, ProvidersStore, Updating};
use crate::{Setup, text};

/// How long the window waits after the side panels stop being resized before it saves their width.
const SAVE_UI_STATE_AFTER: Duration = Duration::from_millis(500);

/// The least size of a main window at the text size of `appearance`: no narrower than a page
/// beside its margin, its reading column at its least (the list gives its room first); no lower
/// than a dialog is wide. gpui takes it as the window opens only: a text size changed while a
/// window is open holds for the windows opened after
/// ([#757](https://github.com/gargouille-dev/gargouille/issues/757)).
fn main_window_least_size(appearance: &Appearance) -> gpui_kit::Size<gpui_kit::Pixels> {
    let rem = gpui_kit::Pixels::from(f32::from(appearance.text_size));
    gpui_kit::size(page_least_width(rem), Width::Dialog.rems().to_pixels(rem))
}

/// The options a main window opens with, at the text size of `appearance`.
///
/// The title bar is the app's on every platform (it holds the palette): over the system's on
/// macOS and Windows, the window's decorations asked for on Linux, under the system's where the
/// desktop keeps them. On Linux the app id names the window to the desktop, which finds its
/// `.desktop` file by it (its dock icon, its pin): gpui's app identity does not set it there.
fn main_window_options(appearance: &Appearance) -> WindowOptions {
    WindowOptions {
        window_min_size: Some(main_window_least_size(appearance)),
        app_id: Some(AppIdentity::GARGOUILLE.id.to_owned()),
        ..TitleBar::window_options(text("app.name"))
    }
}

/// Opens a main window on what runs: `Background::show_window` opens it once.
///
/// `should_close` says whether it may close as the user closes it.
pub(crate) fn open_window(
    setup: Arc<Setup>,
    runner: Entity<EngineRunner>,
    should_close: MayClose,
    cx: &mut App,
) -> Task<anyhow::Result<(AnyWindowHandle, Entity<Workspace>)>> {
    // Every window looks as `settings.toml` says from its first frame, and is no smaller than its
    // text size needs.
    let shared = SharedSettings::install(setup.settings.clone(), cx);
    let options = main_window_options(&shared.read(cx).settings().appearance);
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            let ui_state = UiStateFile::load(setup.ui_state.clone());
            // The default without a stored width, whatever another window left.
            let width = ui_state
                .state()
                .side_panel_width
                .map_or(SidePanelWidth::default().0, side_panel_width);
            SidePanelWidth::set(width, cx);
            SidePanelCollapsed::set(ui_state.state().side_panel_collapsed, cx);
            BriefsOffDismissed::set(ui_state.state().briefs_off_dismissed, cx);
            let resized = cx.observe_global::<SidePanelWidth>(Workspace::ui_state_changed);
            let collapsed = cx.observe_global::<SidePanelCollapsed>(Workspace::ui_state_changed);
            let dismissed = cx.observe_global::<BriefsOffDismissed>(Workspace::ui_state_changed);
            // When what had the focus goes (the list of a place left, a tab closed, the frame of a
            // restart), the workspace takes it back: its shortcuts would stop reaching it.
            // Not from a dialog over it (the settings, a form), which keeps its own.
            let focus_lost = cx.on_focus_lost(window, |workspace, window, cx| {
                if !gargouille_ui::has_open_dialog(window, cx) {
                    window.focus(&workspace.focus, cx);
                }
            });
            // The desktop turned light or dark: the System theme follows it. gpui tells this
            // observer once as the window opens too (`open_window` defers `appearance_changed`),
            // so a desktop that turned while no window was open (closed to the tray) is caught.
            let appearance = cx.observe_window_appearance(window, |_, window, cx| window_appearance_said(window, cx));
            // Coming forward, the window reads the system's reduced motion again where the
            // platform does not say when it changes (macOS, Windows), and the items it shows
            // their details when stale or old (#926).
            let activation = cx.observe_window_activation(window, |workspace, window, cx| {
                if window.is_window_active() {
                    SharedSettings::window_came_forward(cx);
                    if let Content::Running(shell) = &workspace.content {
                        shell.read(cx).refresh_shown(cx);
                    }
                }
            });
            let agents = cx.new(|cx| {
                let (vault, programs) = (Arc::clone(&setup.vault), setup.programs.clone());
                AgentsStore::new(setup.agents.clone(), vault, programs, cx)
            });
            let providers = cx.new(|_| ProvidersStore::new(agents.clone()));
            let connections = cx.new(|cx| ConnectionsStore::new(Arc::clone(&setup), cx));
            let engine_files = cx.subscribe(&connections, |workspace: &mut Workspace, _, EngineFilesChanged, cx| {
                workspace.restart(cx);
            });
            let updates = match Updating::global(cx) {
                Updating::Itself(state) => Some(cx.subscribe_in(&state, window, |_, state, checked, window, cx| {
                    version::tell(state, checked, window, cx);
                })),
                Updating::Blocked(_) | Updating::Command(_) | Updating::Nobody => None,
            };
            let focus = cx.focus_handle();
            let stores = Stores {
                connections: connections.clone(),
                agents: agents.clone(),
                providers: providers.clone(),
                app: SharedSettings::install(setup.settings.clone(), cx),
                notices: SharedNotifications::install(setup.notifications.clone(), Arc::clone(&setup.desktop), cx),
                data: setup.data(),
            };
            let settings_dialog = cx.new(|cx| SettingsDialog::new(stores, focus.clone(), window, cx));
            let open = ui_state.state().open.clone();
            // Closing it may keep Gargouille running, or ask first.
            let chrome = cx.new(|cx| WindowChrome::new(should_close, window, cx));
            // While the engine starts, the title bar is the workspace's to draw; then its frame's.
            let chrome_changed = cx.observe(&chrome, |workspace: &mut Workspace, _, cx| {
                if matches!(workspace.content, Content::Starting) {
                    cx.notify();
                }
            });
            let mut workspace = Workspace {
                setup,
                content: Content::Starting,
                engine: None,
                connections,
                agents,
                providers,
                settings_dialog,
                window: window.window_handle(),
                focus,
                chrome,
                _chrome: chrome_changed,
                count: Vec::new(),
                counted: None,
                ui_state,
                open,
                overlaps: runner.read(cx).started_over_a_running_engine(),
                _engine: cx.observe_in(&runner, window, |workspace, _, window, cx| {
                    workspace.engine_changed(window, cx);
                }),
                runner,
                pending: None,
                saving: None,
                _engine_files: engine_files,
                _resized: resized,
                _collapsed: collapsed,
                _dismissed: dismissed,
                _focus_lost: focus_lost,
                _appearance: appearance,
                _activation: activation,
                _updates: updates,
            };
            // Something has the focus, so the window's shortcuts reach the workspace.
            window.focus(&workspace.focus, cx);
            workspace.start(window, cx);
            workspace
        })
    })
}

/// `window` says it is light or dark: the shared settings follow the desktop with it.
fn window_appearance_said(window: &Window, cx: &mut App) {
    if let Some(shared) = SharedSettings::global(cx) {
        let appearance = window.appearance();
        shared.update(cx, |shared, cx| shared.desktop_changed(appearance, cx));
    }
}

/// The side panels' width stored as `rems`, within what a side panel may be.
fn side_panel_width(rems: f32) -> Rems {
    Rems(rems.clamp(Width::Sidebar.rems().0, Width::Sheet.rems().0))
}

/// The content of the main window.
pub struct Workspace {
    setup: Arc<Setup>,
    /// The engine, which goes on when the window closes.
    runner: Entity<EngineRunner>,
    content: Content,
    engine: Option<Arc<Engine>>,
    /// The connections, kept as the agents are.
    connections: Entity<ConnectionsStore>,
    /// The coding agents, whatever the engine: kept across restarts, as the settings are.
    agents: Entity<AgentsStore>,
    /// The AI providers, kept as the agents are.
    providers: Entity<ProvidersStore>,
    /// The settings' dialog, whatever the frame under it.
    settings_dialog: Entity<SettingsDialog>,
    /// The main window.
    window: AnyWindowHandle,
    /// Its title bar, and what closing it asks first.
    chrome: Entity<WindowChrome>,
    _chrome: Subscription,
    focus: FocusHandle,
    /// Following the frame: what needs the user, for the window's title, and its tabs; dropped
    /// with the engine.
    count: Vec<Subscription>,
    /// How many things need the user, as the window's title says.
    counted: Option<usize>,
    /// `ui.toml`: how the user left the window.
    ui_state: UiStateFile,
    /// The tabs open in the frame shown, or in the last one, for the next one and for `ui.toml`.
    open: OpenTabs,
    /// How many engines had started over a running one when its frame last started: one more
    /// since is told.
    overlaps: usize,
    /// Following the engine: the frame is of the one that runs.
    _engine: Subscription,
    /// What `ui.toml` is to say once the resizing stops, or the side panel was collapsed or
    /// shown; saved when the workspace goes, if it has not been yet.
    pending: Option<UiState>,
    /// Saving `ui.toml` once the resizing stops; replaced (so cancelled) by each new change.
    saving: Option<Task<()>>,
    /// The connections changed, which the engine starts on: it starts again.
    _engine_files: Subscription,
    _resized: Subscription,
    _collapsed: Subscription,
    _dismissed: Subscription,
    _focus_lost: Subscription,
    /// Following the desktop's light or dark, for the System theme.
    _appearance: Subscription,
    /// Its coming forward: the system's reduced motion read again.
    _activation: Subscription,
    /// What the checks for updates asked for found, told in the window.
    _updates: Option<Subscription>,
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace")
            .field("content", &self.content)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
enum Content {
    /// Before the first start.
    Starting,
    Running(Entity<Shell>),
    Failed(Entity<Stopped>),
}

impl Workspace {
    /// Shows the frame of the engine that runs, or why it could not start.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        let (running, overlaps) = {
            let runner = self.runner.read(cx);
            (runner.running(), runner.started_over_a_running_engine())
        };
        if overlaps > self.overlaps {
            push_notification(
                window,
                cx,
                Notification::new(AlertVariant::Warning, text("engine.restarted_over_busy")),
            );
        }
        self.overlaps = overlaps;
        match running {
            Ok((engine, bridge)) => {
                self.set_engine(Some(&bridge), cx);
                let shell = {
                    let connections = self.connections.clone();
                    let (settings, open, chrome) = (&self.settings_dialog, self.open.clone(), self.chrome.clone());
                    cx.new(|cx| Shell::new(&connections, bridge.clone(), settings, open, chrome, window, cx))
                };
                // Set before the bridge's first round applies: the items it reads show at once.
                let items = Rc::clone(bridge.read(cx).live());
                let frame = live::Frame {
                    live: items,
                    engine: Arc::clone(&engine),
                    shell: shell.downgrade(),
                    window: self.window,
                };
                live::install(Some(frame), cx);
                images::install(Some(Arc::clone(&engine)), cx);
                // The title counts what needs the user: the inbox's items, the agents' requests.
                let inbox = bridge.read(cx).inbox().clone();
                let counted = bridge.clone();
                self.count = vec![
                    cx.observe_in(&bridge, window, |workspace, bridge, window, cx| {
                        workspace.show_count(Some(&bridge), window, cx);
                    }),
                    cx.observe_in(&inbox, window, move |workspace, _, window, cx| {
                        workspace.show_count(Some(&counted), window, cx);
                    }),
                    cx.subscribe(&shell, |workspace, shell, TabsChanged, cx| {
                        workspace.open = shell.read(cx).open_tabs();
                        workspace.ui_state_changed(cx);
                    }),
                ];
                self.open = shell.read(cx).open_tabs();
                self.show_count(Some(&bridge), window, cx);
                self.content = Content::Running(shell);
                self.ui_state_changed(cx);
                self.engine = Some(engine);
            }
            Err(error) => {
                let chrome = self.chrome.clone();
                self.content = Content::Failed(cx.new(|cx| Stopped::new(error, chrome, cx)));
                self.show_count(None, window, cx);
            }
        }
        cx.notify();
    }

    /// Lets go of the engine: the frame, the settings' hold, the live items.
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.content = Content::Starting;
        self.count.clear();
        self.engine = None;
        self.set_engine(None, cx);
        // The last engine's items, references and images go with it.
        live::install(None, cx);
        images::install(None, cx);
        cx.notify();
    }

    /// What outlives the frames is on `bridge`'s engine from now on, or on none.
    fn set_engine(&self, bridge: Option<&Entity<Bridge>>, cx: &mut Context<Self>) {
        self.agents
            .update(cx, |agents, cx| agents.set_engine(bridge.cloned(), cx));
        let running = bridge.map(|bridge| bridge.read(cx).engine().providers());
        self.providers
            .update(cx, |providers, cx| providers.set_engine(running, cx));
        self.connections
            .update(cx, |connections, cx| connections.set_engine(bridge.cloned(), cx));
    }

    /// Starts the engine again on what the files say now, after the settings changed them
    /// ([`EngineRunner::restart`]). The frame follows it, as it does however the engine restarts.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.runner.update(cx, EngineRunner::restart);
    }

    /// The engine was let go of, or the next one started or could not: the frame lets go of the
    /// one it shows, which a restart waits for, and starts again once there is something to show.
    fn engine_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let runner = self.runner.read(cx);
        let shown = match (&self.engine, runner.engine()) {
            (Some(shown), Some(running)) => Arc::ptr_eq(shown, running),
            _ => false,
        };
        if shown {
            return;
        }
        // Let go of for good, Gargouille quits: nothing failed, so nothing is said.
        if runner.restarting() || runner.closed() {
            self.stop(cx);
        } else {
            self.start(window, cx);
        }
    }

    /// The running engine, if it started.
    #[must_use]
    pub fn engine(&self) -> Option<&Arc<Engine>> {
        self.engine.as_ref()
    }

    /// The app's files, tokens and source kinds.
    #[must_use]
    pub fn setup(&self) -> &Arc<Setup> {
        &self.setup
    }

    /// The settings' dialog.
    #[must_use]
    pub fn settings_dialog(&self) -> &Entity<SettingsDialog> {
        &self.settings_dialog
    }

    /// Opens the settings, on the page seen last.
    pub fn open_settings(&self, window: &mut Window, cx: &mut App) {
        self.settings_dialog
            .update(cx, |settings, cx| settings.open(window, cx));
    }

    /// Opens the settings on `page`.
    pub fn open_page(&self, page: SettingsPage, window: &mut Window, cx: &mut App) {
        self.settings_dialog
            .update(cx, |settings, cx| settings.open_page(page, window, cx));
    }

    /// Closes the settings, if they are open.
    pub(crate) fn close_settings(&self, window: &mut Window, cx: &mut App) {
        self.settings_dialog
            .update(cx, |settings, cx| settings.close(window, cx));
    }

    /// The frame of an engine that could not start, when it could not.
    #[must_use]
    pub fn stopped(&self) -> Option<&Entity<Stopped>> {
        match &self.content {
            Content::Failed(stopped) => Some(stopped),
            Content::Running(_) | Content::Starting => None,
        }
    }

    /// The frame, when the engine started.
    #[must_use]
    pub fn shell(&self) -> Option<&Entity<Shell>> {
        match &self.content {
            Content::Running(shell) => Some(shell),
            Content::Failed(_) | Content::Starting => None,
        }
    }

    /// The inbox's list, when the engine started.
    #[must_use]
    pub fn inbox<'a>(&'a self, cx: &'a App) -> Option<&'a Entity<InboxView>> {
        self.shell().map(|shell| shell.read(cx).inbox())
    }

    /// Acts on the frame, when the engine started.
    fn with_shell(&self, cx: &mut Context<Self>, act: impl FnOnce(&mut Shell, &mut Context<Shell>)) {
        if let Some(shell) = self.shell() {
            shell.update(cx, act);
        }
    }

    /// The side panels were resized, the side panel collapsed or shown, the notice that briefs are
    /// off dismissed, or the tabs changed: saved half a second after the last change. Back to what is on disk,
    /// nothing is; a width never changed is not written.
    fn ui_state_changed(&mut self, cx: &mut Context<Self>) {
        let saved = self.ui_state.state();
        let width = SidePanelWidth::get(cx);
        let state = UiState {
            side_panel_width: if width
                == saved
                    .side_panel_width
                    .map_or(SidePanelWidth::default().0, side_panel_width)
            {
                saved.side_panel_width
            } else {
                Some(width.0)
            },
            side_panel_collapsed: SidePanelCollapsed::get(cx),
            briefs_off_dismissed: BriefsOffDismissed::get(cx),
            open: self.open.clone(),
        };
        if state == *saved {
            self.pending = None;
            self.saving = None;
            return;
        }
        self.pending = Some(state);
        self.saving = Some(cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(SAVE_UI_STATE_AFTER).await;
            let _ = workspace.update(cx, |workspace, _| workspace.save_ui_state());
        }));
    }

    /// Writes what `ui.toml` is to say, if anything: a few bytes, so at once, on this thread. When
    /// it fails, it is still to say.
    fn save_ui_state(&mut self) {
        let Some(state) = self.pending.take() else { return };
        if let Err(error) = self.ui_state.save(&state) {
            tracing::warn!("cannot write {}: {error}", self.ui_state.path().display());
            self.pending = Some(state);
        }
    }

    /// Says in the window's title how many things need the user (`bridge`'s count; none without
    /// an engine): the platforms offer no badge on the dock or the taskbar through gpui.
    fn show_count(&mut self, bridge: Option<&Entity<Bridge>>, window: &mut Window, cx: &mut Context<Self>) {
        let count = bridge.map_or(0, |bridge| bridge.read(cx).needs_you(cx));
        if self.counted == Some(count) {
            return;
        }
        self.counted = Some(count);
        let title = window_title(count);
        self.chrome
            .update(cx, |chrome, cx| chrome.set_title(title.into(), window, cx));
    }
}

impl Drop for Workspace {
    /// The window closes, or the app quits: what was not saved yet is.
    fn drop(&mut self) {
        self.save_ui_state();
    }
}

/// The window's title, with how many things need the user when some do.
fn window_title(count: usize) -> String {
    if count == 0 {
        text("app.name").to_string()
    } else {
        rust_i18n::t!("app.title_count", name = text("app.name"), count = count).into_owned()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.content {
            Content::Running(shell) => shell.clone().into_any_element(),
            Content::Failed(stopped) => stopped.clone().into_any_element(),
            Content::Starting => AppFrame::new("window")
                .label(text("app.name"))
                .title_bar(self.chrome.read(cx).title_bar(cx))
                .into_any_element(),
        };
        div()
            .id("workspace")
            .key_context(WORKSPACE)
            .track_focus(&self.focus)
            .on_action(cx.listener(|workspace, _: &OpenSettings, window, cx| {
                workspace.open_settings(window, cx);
            }))
            .on_action(|_: &CheckForUpdates, window, cx| version::check(window, cx))
            .on_action(cx.listener(|workspace, _: &ShowInbox, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.go_to(Place::Inbox, window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &ShowAgents, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.go_to(Place::Agents, window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &ShowViews, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.go_to(Place::Views, window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &ToggleSidePanel, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.toggle_list(window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &NextTab, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.step(true, window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &PreviousTab, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.step(false, window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &CloseTab, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.close_active(window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &SearchInbox, window, cx| {
                // Only while the inbox is shown: elsewhere the keys are left to what has the focus.
                match &workspace.content {
                    Content::Running(shell) if shell.read(cx).place() == Place::Inbox => {
                        shell.update(cx, |shell, cx| shell.search_inbox(window, cx));
                    }
                    Content::Running(_) | Content::Failed(_) | Content::Starting => cx.propagate(),
                }
            }))
            .on_action(cx.listener(|workspace, _: &NewSession, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.new_session(window, cx));
            }))
            .on_action(cx.listener(|workspace, _: &FocusCommandPalette, window, cx| {
                workspace.with_shell(cx, |shell, cx| shell.focus_palette(window, cx));
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gargouille_ui::tokens;

    #[test]
    fn the_main_windows_least_size_is_the_stored_text_sizes() {
        let at = |text_size| {
            main_window_least_size(&Appearance {
                text_size,
                ..Appearance::default()
            })
        };
        let (default, large) = (at(14), at(18));
        let rem = tokens::base_font_size();
        assert_eq!(default.width, page_least_width(rem), "the page beside its margin");
        assert_eq!(default.height, Width::Dialog.rems().to_pixels(rem), "a dialog's width");
        let scale = 18. / 14.;
        assert!(
            (f32::from(large.width) - f32::from(default.width) * scale).abs() < 0.5,
            "{large:?} at 18, {default:?} at 14"
        );
        assert!((f32::from(large.height) - f32::from(default.height) * scale).abs() < 0.5);
    }

    #[test]
    fn the_main_window_names_its_desktop_file() {
        let appearance = Appearance::default();
        let options = main_window_options(&appearance);
        assert_eq!(options.app_id.as_deref(), Some("dev.gargouille.Gargouille"));
        assert_eq!(options.window_min_size, Some(main_window_least_size(&appearance)));
    }
}
