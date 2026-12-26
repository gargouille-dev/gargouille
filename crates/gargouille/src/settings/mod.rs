//! The settings, in a dialog over the window ([`SettingsDialog`]): a tree of their pages
//! ([`SettingsPage`]), the sections with each connection and each agent under them, and the page
//! chosen in it.
//!
//! What the pages show comes from [`Settings`]: `sources.toml`, which tokens the keychain holds,
//! what the running engine says of each connection and who its token belongs to; and, for the
//! agents and the AI providers, from `state::AgentsStore` and `state::ProvidersStore`. A change (a connection added in its dialog, a feed removed,
//! a default agent) is written through `SourcesFile`, `AgentsFile` and the vault, then the engine
//! starts again on it (`agents.toml` is given to the running engine instead: running sessions
//! keep going); the settings stay open.

mod appearance_page;
mod components;
mod connection;
mod dialog;
mod feeds;
mod matching;
mod navigation;
mod notifications_page;
mod page;
mod pages;
mod providers;
mod providers_page;
mod search;
mod setting;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use gargouille_engine::{ConnectionCheck, ConnectionStatus, Engine, SourcesConfig, SourcesFile, account};
use gargouille_model::Timestamp;
use gargouille_source::{Auth, ConnectionConfig, FeedConfig, TokenUse};
use gargouille_ui::{AlertDialog, AlertVariant, Notification, open_alert_dialog, push_notification};
use gpui_kit::{App, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window};

pub use self::connection::{add_connection, replace_token, write_token};
pub use self::dialog::{OpenPage, SettingsDialog};
pub use self::feeds::add_feed;
pub use self::navigation::{Section, SettingsPage};
pub(crate) use self::page::feed_about;
use crate::setup::off_the_ui;
use crate::shared_settings::SharedSettings;
use crate::state::{AgentsStore, Bridge, ProvidersStore, SyncStatus};
use crate::{Setup, text};

/// Whether a connection has a token in the vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Stored,
    Missing,
    NotNeeded,
}

/// Who a connection's token belongs to, as the source said when asked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Check {
    /// Being asked.
    Checking,
    /// What its tokens are and may do (the write token's when one is stored), and when that
    /// was said.
    Signed { check: Box<ConnectionCheck>, at: Timestamp },
    /// The source could not tell: why.
    Failed(SharedString),
}

/// What the settings show, shared by their pages, whatever the engine: `sources.toml`,
/// the tokens kept, and what the running engine says of each connection; and the stores of what has
/// one of its own (the agents, the AI providers).
pub struct Settings {
    setup: Arc<Setup>,
    /// What `sources.toml` says, or why it cannot be read.
    sources: Result<SourcesConfig, SharedString>,
    tokens: HashMap<String, Token>,
    /// The connections with a write token in the vault.
    write_tokens: HashSet<String>,
    /// The running engine and its bridge, when it started.
    engine: Option<(Arc<Engine>, Entity<Bridge>)>,
    /// Who each connection's token belongs to, asked to the running engine.
    checks: HashMap<String, Check>,
    /// The checks in flight, by connection; a new one replaces (cancels) the last.
    checking: HashMap<String, Task<()>>,
    /// Looking up which tokens are stored.
    lookup: Option<Task<()>>,
    /// Removing tokens, by what goes (a connection's tokens, a write token): each runs to its
    /// end, another removal does not cancel it.
    removing: HashMap<String, Task<()>>,
    /// Following the running engine's status.
    status_changes: Option<Subscription>,
    /// The coding agents.
    agents: Entity<AgentsStore>,
    _agents_changes: Subscription,
    /// The AI providers.
    providers: Entity<ProvidersStore>,
    _providers_changes: Subscription,
    /// `settings.toml`: where new sessions' folders are made, how the windows look.
    app: Entity<SharedSettings>,
    /// Following `settings.toml`'s changes.
    _app_changes: Subscription,
}

/// What the engine starts on changed (`sources.toml`, `agents.toml`, a token): it has to start
/// again to read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineFilesChanged;

impl EventEmitter<EngineFilesChanged> for Settings {}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("checks", &self.checks)
            .finish_non_exhaustive()
    }
}

impl Settings {
    /// The settings of `setup`, of `agents` and of `providers`; [`EngineFilesChanged`] says when the engine has to
    /// start again.
    pub(crate) fn new(
        setup: Arc<Setup>,
        agents: Entity<AgentsStore>,
        providers: Entity<ProvidersStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = SharedSettings::install(setup.settings.clone(), cx);
        let app_changes = cx.observe(&app, |_, _, cx| cx.notify());
        let agents_changes = cx.observe(&agents, |_, _, cx| cx.notify());
        let providers_changes = cx.observe(&providers, |_, _, cx| cx.notify());
        let mut settings = Self {
            setup,
            sources: Err(SharedString::default()),
            tokens: HashMap::new(),
            write_tokens: HashSet::new(),
            engine: None,
            checks: HashMap::new(),
            checking: HashMap::new(),
            lookup: None,
            removing: HashMap::new(),
            status_changes: None,
            agents,
            _agents_changes: agents_changes,
            providers,
            _providers_changes: providers_changes,
            app,
            _app_changes: app_changes,
        };
        settings.reload(cx);
        settings
    }

    /// The engine started (`bridge` is on it), or did not: what was asked of the last one goes.
    pub fn set_engine(&mut self, bridge: Option<Entity<Bridge>>, cx: &mut Context<Self>) {
        self.engine = bridge.map(|bridge| (Arc::clone(bridge.read(cx).engine()), bridge));
        self.status_changes = self
            .status(cx)
            .cloned()
            .map(|status| cx.observe(&status, |_, _, cx| cx.notify()));
        self.checks.clear();
        self.checking.clear();
        cx.notify();
    }

    /// The running engine, when it started.
    pub(crate) fn engine(&self) -> Option<Arc<Engine>> {
        self.engine.as_ref().map(|(engine, _)| Arc::clone(engine))
    }

    /// The running engine's status.
    fn status<'a>(&self, cx: &'a App) -> Option<&'a Entity<SyncStatus>> {
        self.engine.as_ref().map(|(_, bridge)| bridge.read(cx).status())
    }

    /// The app's files, tokens and source kinds.
    pub(crate) fn setup(&self) -> &Arc<Setup> {
        &self.setup
    }

    /// The connections in `sources.toml`; none when it cannot be read.
    pub(crate) fn connections(&self) -> &[ConnectionConfig] {
        self.sources
            .as_ref()
            .map_or(&[][..], |sources| sources.connections.as_slice())
    }

    /// The connection `id`, if `sources.toml` has it.
    pub(crate) fn connection(&self, id: &str) -> Option<&ConnectionConfig> {
        self.connections().iter().find(|connection| connection.id == id)
    }

    /// The feed `id`, if `sources.toml` has it.
    pub(crate) fn feed(&self, id: &str) -> Option<&FeedConfig> {
        self.sources
            .as_ref()
            .ok()
            .and_then(|sources| sources.feeds.iter().find(|feed| feed.id == id))
    }

    /// The feeds read through connection `id`.
    fn feeds_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a FeedConfig> + 'a {
        self.sources
            .as_ref()
            .map_or(&[][..], |sources| sources.feeds.as_slice())
            .iter()
            .filter(move |feed| feed.connection == id)
    }

    /// Reads `sources.toml` again, and which tokens are stored.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.sources = SourcesConfig::load(&self.setup.sources).map_err(|error| error.to_string().into());
        let asks: Vec<(String, bool)> = self
            .connections()
            .iter()
            .map(|connection| (connection.id.clone(), connection.auth == Auth::Token))
            .collect();
        let vault = Arc::clone(&self.setup.vault);
        self.lookup = Some(cx.spawn(async move |settings, cx| {
            let (mut tokens, mut write_tokens) = (HashMap::new(), HashSet::new());
            for (id, needs) in asks {
                let token = if needs {
                    let name = account(&id, TokenUse::Write);
                    if off_the_ui(&vault, move |vault| vault.has(name)).await == Ok(true) {
                        write_tokens.insert(id.clone());
                    }
                    let name = account(&id, TokenUse::Read);
                    match off_the_ui(&vault, move |vault| vault.has(name)).await {
                        Ok(true) => Token::Stored,
                        _ => Token::Missing,
                    }
                } else {
                    Token::NotNeeded
                };
                tokens.insert(id, token);
            }
            let _ = settings.update(cx, |settings, cx| {
                settings.tokens = tokens;
                settings.write_tokens = write_tokens;
                settings.lookup = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// `sources.toml` or a token changed: read them again, and ask for the engine
    /// to start again on them ([`EngineFilesChanged`]).
    pub(crate) fn changed(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        cx.emit(EngineFilesChanged);
    }

    /// Asks the running engine who `id`'s token belongs to: the "Test connection".
    pub fn check(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((engine, _)) = &self.engine else {
            self.checks
                .insert(id.to_owned(), Check::Failed(text("settings.check.no_engine")));
            cx.notify();
            return;
        };
        let call = engine.account(id.to_owned());
        let key = id.to_owned();
        let task = cx.spawn(async move |settings, cx| {
            let outcome = call.await;
            let _ = settings.update(cx, |settings, cx| {
                let check = match outcome {
                    Ok(check) => {
                        // The check read the keychain: whether a write token is there is known
                        // anew.
                        if check.write.is_some() {
                            settings.write_tokens.insert(key.clone());
                        } else {
                            settings.write_tokens.remove(&key);
                        }
                        Check::Signed {
                            check: Box::new(check),
                            at: Timestamp::now(),
                        }
                    }
                    Err(error) => Check::Failed(error.to_string().into()),
                };
                settings.checking.remove(&key);
                settings.checks.insert(key, check);
                cx.notify();
            });
        });
        self.checks.insert(id.to_owned(), Check::Checking);
        self.checking.insert(id.to_owned(), task);
        cx.notify();
    }

    /// Asks who each connection with a token signs in as, once per engine: the connections'
    /// pages show the login and whether it can act.
    fn check_all_once(&mut self, cx: &mut Context<Self>) {
        if self.engine.is_none() {
            return;
        }
        let unasked: Vec<String> = self
            .connections()
            .iter()
            .filter(|connection| connection.auth == Auth::Token && !self.checks.contains_key(&connection.id))
            .map(|connection| connection.id.clone())
            .collect();
        for id in unasked {
            self.check(&id, cx);
        }
    }

    /// `page` is shown: what it shows is asked to the running engine, once per engine
    /// (who each connection signs in as; the AI providers and what each speaks). The pages that
    /// are views of their own ask for it themselves.
    fn shown(&mut self, page: &SettingsPage, cx: &mut Context<Self>) {
        match page {
            SettingsPage::Section(Section::Connections) | SettingsPage::Connection(_) => self.check_all_once(cx),
            SettingsPage::Section(Section::Providers) => self.providers.update(cx, ProvidersStore::list_once),
            SettingsPage::Section(Section::Agents | Section::Appearance | Section::Notifications)
            | SettingsPage::Agent(_) => {}
        }
    }

    /// What the running engine says of connection `id`.
    fn status_of(&self, id: &str, cx: &App) -> Option<ConnectionStatus> {
        self.status(cx)?.read(cx).get().connections.get(id).cloned()
    }

    /// The errors of the feeds, by feed, as the running engine says them.
    fn feed_errors(&self, cx: &App) -> BTreeMap<String, String> {
        let Some(status) = self.status(cx) else {
            return BTreeMap::new();
        };
        status
            .read(cx)
            .get()
            .feeds
            .iter()
            .filter_map(|(id, feed)| Some((id.clone(), feed.error.clone()?)))
            .collect()
    }

    /// What is wrong with connection `id`, if anything: no token kept, what the engine last
    /// failed on, or that it cannot be reached.
    fn problem(&self, id: &str, cx: &App) -> Option<SharedString> {
        if self.tokens.get(id) == Some(&Token::Missing) {
            return Some(text("settings.token.missing"));
        }
        let status = self.status_of(id, cx)?;
        if let Some(error) = status.error {
            return Some(error.into());
        }
        status.offline_since.map(|_| text("settings.offline"))
    }

    /// Removes connection `id`, its feeds and both its tokens.
    fn remove_connection(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let removed = SourcesFile::open(&self.setup.sources).and_then(|mut file| {
            file.remove_connection(id)?;
            file.save()
        });
        if let Err(error) = removed {
            push_notification(
                window,
                cx,
                Notification::new(AlertVariant::Destructive, error.to_string()),
            );
            return;
        }
        let vault = Arc::clone(&self.setup.vault);
        let id = id.to_owned();
        self.checks.remove(&id);
        self.checking.remove(&id);
        self.changed(cx);
        let key = format!("connection/{id}");
        if self.removing.contains_key(&key) {
            // Already going.
            return;
        }
        let task_key = key.clone();
        let task = cx.spawn(async move |settings, cx| {
            // Both tokens go: nothing is left in the keychain for a connection that is gone.
            for usage in [TokenUse::Read, TokenUse::Write] {
                let name = account(&id, usage);
                if let Err(error) = off_the_ui(&vault, move |vault| vault.delete(name)).await {
                    tracing::warn!("cannot remove a token of {id}: {error}");
                }
            }
            let _ = settings.update(cx, |settings, cx| {
                settings.removing.remove(&task_key);
                cx.notify();
            });
        });
        self.removing.insert(key, task);
    }

    /// Removes connection `id`'s write token: it acts with its read token again.
    fn remove_write_token(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let vault = Arc::clone(&self.setup.vault);
        let id = id.to_owned();
        let key = format!("write/{id}");
        if self.removing.contains_key(&key) {
            // Already going.
            return;
        }
        let task_key = key.clone();
        let task = cx.spawn_in(window, async move |settings, cx| {
            let name = account(&id, TokenUse::Write);
            let removed = off_the_ui(&vault, move |vault| vault.delete(name)).await;
            let _ = settings.update_in(cx, |settings, window, cx| {
                settings.removing.remove(&task_key);
                match removed {
                    Ok(()) => settings.changed(cx),
                    Err(error) => push_notification(
                        window,
                        cx,
                        Notification::new(
                            AlertVariant::Destructive,
                            format!("{}: {error}", text("settings.error.keychain")),
                        ),
                    ),
                }
            });
        });
        self.removing.insert(key, task);
    }

    /// Hides connection `connection`'s default view `view` (#420), or shows it again: written to
    /// `sources.toml`, the engine starts again without it, or with it. Whether it was written;
    /// what went wrong is told.
    pub fn set_view_hidden(
        &mut self,
        connection: &str,
        view: &str,
        hidden: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let written = SourcesFile::open(&self.setup.sources).and_then(|mut file| {
            file.set_view_hidden(connection, view, hidden)?;
            file.save()
        });
        match written {
            Ok(()) => {
                self.changed(cx);
                true
            }
            Err(error) => {
                push_notification(
                    window,
                    cx,
                    Notification::new(AlertVariant::Destructive, error.to_string()),
                );
                false
            }
        }
    }

    /// Removes feed `id`; its connection stays.
    fn remove_feed(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let removed = SourcesFile::open(&self.setup.sources).and_then(|mut file| {
            file.remove_feed(id)?;
            file.save()
        });
        match removed {
            Ok(()) => self.changed(cx),
            Err(error) => push_notification(
                window,
                cx,
                Notification::new(AlertVariant::Destructive, error.to_string()),
            ),
        }
    }
}

/// Asks before removing connection `id` from `settings`, then removes it.
pub fn confirm_remove(settings: &Entity<Settings>, id: &str, window: &mut Window, cx: &mut App) {
    let host = settings
        .read(cx)
        .connection(id)
        .map_or_else(|| id.to_owned(), |connection| host(&connection.url));
    let (settings, id) = (settings.downgrade(), id.to_owned());
    open_alert_dialog(window, cx, move |_, _| {
        let (settings, id) = (settings.clone(), id.clone());
        AlertDialog::new(
            rust_i18n::t!("settings.remove.title", connection = host).into_owned(),
            text("settings.remove.description"),
            text("settings.remove.ok"),
            text("dialog.cancel"),
        )
        .destructive()
        .on_confirm(move |window, cx| {
            let _ = settings.update(cx, |settings, cx| settings.remove_connection(&id, window, cx));
        })
    });
}

/// Asks before removing connection `id`'s write token from `settings`, then removes it.
pub fn confirm_remove_write_token(settings: &Entity<Settings>, id: &str, window: &mut Window, cx: &mut App) {
    let host = settings
        .read(cx)
        .connection(id)
        .map_or_else(|| id.to_owned(), |connection| host(&connection.url));
    let (settings, id) = (settings.downgrade(), id.to_owned());
    open_alert_dialog(window, cx, move |_, _| {
        let (settings, id) = (settings.clone(), id.clone());
        AlertDialog::new(
            rust_i18n::t!("settings.write_token.remove.title", connection = host).into_owned(),
            text("settings.write_token.remove.description"),
            text("settings.remove.ok"),
            text("dialog.cancel"),
        )
        .destructive()
        .on_confirm(move |window, cx| {
            let _ = settings.update(cx, |settings, cx| settings.remove_write_token(&id, window, cx));
        })
    });
}

/// The host of a connection's address: `https://github.com/` → `github.com`.
pub(crate) fn host(url: &str) -> String {
    let rest = url.trim().strip_prefix("https://").unwrap_or(url.trim());
    rest.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn a_host_is_the_address_without_its_scheme() {
        assert_eq!(host("https://github.com"), "github.com");
        assert_eq!(host("https://gitlab.example.com/"), "gitlab.example.com");
    }
}
