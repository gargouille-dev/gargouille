//! What Gargouille knows of the connections: `sources.toml` (them and their feeds), which of their
//! tokens the keychain holds, who each token signs in as, and what the running engine says of
//! them. A change is written to the file or the keychain, then the engine has to start again on it
//! ([`EngineFilesChanged`]).
//!
//! It knows no window: what goes wrong is what a change returns, for its caller to say.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use futures::channel::oneshot;
use gargouille_engine::{
    ConnectionCheck, ConnectionStatus, Engine, Handle, NewConnection, SourcesConfig, SourcesFile, account,
};
use gargouille_model::Timestamp;
use gargouille_source::{Account, Auth, ConnectionConfig, FeedConfig, SourceKind, TokenUse};
use gpui_kit::{App, Context, Entity, EventEmitter, SharedString, Subscription, Task};

use super::changing::{Changing, at_once, unless_lost};
use super::{Bridge, SyncStatus};
use crate::setup::off_the_ui;
use crate::{Setup, text};

/// Whether a connection has a token in the keychain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenKept {
    Stored,
    Missing,
    NotNeeded,
}

/// Who a connection's token belongs to, as the source said when asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AccountCheck {
    /// Being asked.
    Checking,
    /// What its tokens are and may do (the write token's when one is stored), and when that
    /// was said.
    Signed { check: Box<ConnectionCheck>, at: Timestamp },
    /// The source could not tell: why.
    Failed(SharedString),
}

/// What the engine starts on changed (`sources.toml`, a token): it has to start again to read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EngineFilesChanged;

/// The connections and their feeds, shared by the settings' pages and the window's frame.
pub struct ConnectionsStore {
    /// `sources.toml`, the keychain, and the kinds of source.
    setup: Arc<Setup>,
    /// What `sources.toml` says, or why it cannot be read.
    sources: Result<SourcesConfig, SharedString>,
    tokens: HashMap<String, TokenKept>,
    /// The connections with a write token in the keychain.
    write_tokens: HashSet<String>,
    /// The running engine's bridge, when it started.
    bridge: Option<Entity<Bridge>>,
    /// Who each connection's token belongs to, asked to the running engine.
    checks: HashMap<String, AccountCheck>,
    /// The checks in flight, by connection; a new one replaces (cancels) the last.
    checking: HashMap<String, Task<()>>,
    /// Looking up which tokens are stored.
    lookup: Option<Task<()>>,
    /// Removing tokens, by what goes (a connection's tokens, a write token): each runs to its
    /// end, another removal does not cancel it.
    removing: HashMap<String, Task<()>>,
    /// Following the running engine's status.
    status_changes: Option<Subscription>,
}

impl EventEmitter<EngineFilesChanged> for ConnectionsStore {}

impl std::fmt::Debug for ConnectionsStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionsStore")
            .field("checks", &self.checks)
            .finish_non_exhaustive()
    }
}

impl ConnectionsStore {
    /// The connections of `setup`'s `sources.toml`, their tokens in its keychain.
    pub(crate) fn new(setup: Arc<Setup>, cx: &mut Context<Self>) -> Self {
        let mut store = Self {
            setup,
            sources: Err(SharedString::default()),
            tokens: HashMap::new(),
            write_tokens: HashSet::new(),
            bridge: None,
            checks: HashMap::new(),
            checking: HashMap::new(),
            lookup: None,
            removing: HashMap::new(),
            status_changes: None,
        };
        store.reload(cx);
        store
    }

    /// The engine started (`bridge` is on it), or stopped: what was asked of the last one goes.
    pub(crate) fn set_engine(&mut self, bridge: Option<Entity<Bridge>>, cx: &mut Context<Self>) {
        self.bridge = bridge;
        self.status_changes = self
            .status(cx)
            .cloned()
            .map(|status| cx.observe(&status, |_, _, cx| cx.notify()));
        self.checks.clear();
        self.checking.clear();
        cx.notify();
    }

    // What is known.

    /// The connections in `sources.toml`; none when it cannot be read.
    pub(crate) fn all(&self) -> &[ConnectionConfig] {
        self.sources
            .as_ref()
            .map_or(&[][..], |sources| sources.connections.as_slice())
    }

    /// The connection `id`, if `sources.toml` has it.
    pub(crate) fn get(&self, id: &str) -> Option<&ConnectionConfig> {
        self.all().iter().find(|connection| connection.id == id)
    }

    /// Why `sources.toml` cannot be read, if it cannot.
    pub(crate) fn unreadable(&self) -> Option<&SharedString> {
        self.sources.as_ref().err()
    }

    /// The feeds in `sources.toml`; none when it cannot be read.
    fn feeds(&self) -> &[FeedConfig] {
        self.sources
            .as_ref()
            .map_or(&[][..], |sources| sources.feeds.as_slice())
    }

    /// The feed `id`, if `sources.toml` has it.
    pub(crate) fn feed(&self, id: &str) -> Option<&FeedConfig> {
        self.feeds().iter().find(|feed| feed.id == id)
    }

    /// The feeds read through connection `id`.
    pub(crate) fn feeds_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a FeedConfig> + 'a {
        self.feeds().iter().filter(move |feed| feed.connection == id)
    }

    /// The app's files, tokens and source kinds.
    pub(crate) fn setup(&self) -> &Arc<Setup> {
        &self.setup
    }

    /// The kind of source `connection` is of, if this version knows it.
    pub(crate) fn kind_of(&self, connection: &ConnectionConfig) -> Option<&Arc<dyn SourceKind>> {
        self.setup.kind(&connection.kind)
    }

    /// Whether connection `id` has a token kept, once looked up.
    pub(crate) fn token_of(&self, id: &str) -> Option<TokenKept> {
        self.tokens.get(id).copied()
    }

    /// Whether connection `id` has a write token kept.
    pub(crate) fn has_write_token(&self, id: &str) -> bool {
        self.write_tokens.contains(id)
    }

    /// Who connection `id`'s token belongs to, once asked.
    pub(crate) fn check_of(&self, id: &str) -> Option<&AccountCheck> {
        self.checks.get(id)
    }

    /// The running engine's status.
    fn status<'a>(&self, cx: &'a App) -> Option<&'a Entity<SyncStatus>> {
        self.bridge.as_ref().map(|bridge| bridge.read(cx).status())
    }

    /// What the running engine says of connection `id`.
    fn status_of(&self, id: &str, cx: &App) -> Option<ConnectionStatus> {
        self.status(cx)?.read(cx).get().connections.get(id).cloned()
    }

    /// The errors of the feeds, by feed, as the running engine says them.
    pub(crate) fn feed_errors(&self, cx: &App) -> BTreeMap<String, String> {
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
    pub(crate) fn problem(&self, id: &str, cx: &App) -> Option<SharedString> {
        if self.token_of(id) == Some(TokenKept::Missing) {
            return Some(text("settings.token.missing"));
        }
        let status = self.status_of(id, cx)?;
        if let Some(error) = status.error {
            return Some(error.into());
        }
        status.offline_since.map(|_| text("settings.offline"))
    }

    // Reading the file and the keychain.

    /// Reads `sources.toml` again, and which tokens are stored.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.sources = SourcesConfig::load(&self.setup.sources).map_err(|error| error.to_string().into());
        let asks: Vec<(String, bool)> = self
            .all()
            .iter()
            .map(|connection| (connection.id.clone(), connection.auth == Auth::Token))
            .collect();
        let vault = Arc::clone(&self.setup.vault);
        self.lookup = Some(cx.spawn(async move |store, cx| {
            let (mut tokens, mut write_tokens) = (HashMap::new(), HashSet::new());
            for (id, needs) in asks {
                let token = if needs {
                    let name = account(&id, TokenUse::Write);
                    if off_the_ui(&vault, move |vault| vault.has(name)).await == Ok(true) {
                        write_tokens.insert(id.clone());
                    }
                    let name = account(&id, TokenUse::Read);
                    match off_the_ui(&vault, move |vault| vault.has(name)).await {
                        Ok(true) => TokenKept::Stored,
                        _ => TokenKept::Missing,
                    }
                } else {
                    TokenKept::NotNeeded
                };
                tokens.insert(id, token);
            }
            let _ = store.update(cx, |store, cx| {
                store.tokens = tokens;
                store.write_tokens = write_tokens;
                store.lookup = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// `sources.toml` or a token changed: read again, and the engine is to start again on them.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        cx.emit(EngineFilesChanged);
    }

    // Asking who the tokens belong to.

    /// Asks the running engine who `id`'s token belongs to: the "Test connection".
    pub(crate) fn check(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            let failed = AccountCheck::Failed(text("settings.check.no_engine"));
            self.checks.insert(id.to_owned(), failed);
            cx.notify();
            return;
        };
        let call = engine.account(id.to_owned());
        let key = id.to_owned();
        let task = cx.spawn(async move |store, cx| {
            let outcome = call.await;
            let _ = store.update(cx, |store, cx| {
                let check = match outcome {
                    Ok(check) => {
                        // The check read the keychain: whether a write token is there is known
                        // anew.
                        if check.write.is_some() {
                            store.write_tokens.insert(key.clone());
                        } else {
                            store.write_tokens.remove(&key);
                        }
                        AccountCheck::Signed {
                            check: Box::new(check),
                            at: Timestamp::now(),
                        }
                    }
                    Err(error) => AccountCheck::Failed(error.to_string().into()),
                };
                store.checking.remove(&key);
                store.checks.insert(key, check);
                cx.notify();
            });
        });
        self.checks.insert(id.to_owned(), AccountCheck::Checking);
        self.checking.insert(id.to_owned(), task);
        cx.notify();
    }

    /// Asks who each connection with a token signs in as, once per engine: what shows the login
    /// and whether it can act asks for it.
    pub(crate) fn check_once(&mut self, cx: &mut Context<Self>) {
        if self.bridge.is_none() {
            return;
        }
        let unasked: Vec<String> = self
            .all()
            .iter()
            .filter(|connection| connection.auth == Auth::Token && !self.checks.contains_key(&connection.id))
            .map(|connection| connection.id.clone())
            .collect();
        for id in unasked {
            self.check(&id, cx);
        }
    }

    /// The running engine, when it started.
    fn engine(&self, cx: &App) -> Option<Arc<Engine>> {
        self.bridge.as_ref().map(|bridge| Arc::clone(bridge.read(cx).engine()))
    }

    /// Whether an engine runs: without one, no connection can be tested.
    pub(crate) fn has_engine(&self) -> bool {
        self.bridge.is_some()
    }

    /// Asks the running engine who `token` signs in as on `connection`, which is not saved: nothing
    /// is stored. None without an engine.
    pub(crate) fn test_new(
        &self,
        connection: ConnectionConfig,
        token: Option<String>,
        cx: &App,
    ) -> Option<Handle<Account>> {
        self.engine(cx).map(|engine| engine.test_connection(connection, token))
    }

    // Changing them.

    /// Changes `sources.toml` with `change` and saves it; the engine is to start again on it.
    ///
    /// # Errors
    ///
    /// Why it was not saved: nothing changed.
    pub(crate) fn change<T>(
        &mut self,
        change: impl FnOnce(&mut SourcesFile) -> gargouille_engine::Result<T>,
        cx: &mut Context<Self>,
    ) -> Result<T, SharedString> {
        let changed = SourcesFile::open(&self.setup.sources).and_then(|mut file| {
            let changed = change(&mut file)?;
            file.save()?;
            Ok(changed)
        });
        let changed = changed.map_err(|error| SharedString::from(error.to_string()))?;
        self.changed(cx);
        Ok(changed)
    }

    /// Whether `connection` can be added to `sources.toml` as it is now; nothing is written.
    ///
    /// # Errors
    ///
    /// Why it cannot.
    pub(crate) fn can_add(&self, connection: &NewConnection) -> Result<(), SharedString> {
        SourcesFile::open(&self.setup.sources)
            .and_then(|mut file| file.add_connection(connection))
            .map_err(|error| error.to_string().into())
    }

    /// Adds `connection` to `sources.toml` once its `token`, if it has one, is in the keychain: no
    /// connection is ever without its token. Given up when the task is dropped.
    pub(crate) fn add(
        &self,
        connection: NewConnection,
        token: Option<String>,
        cx: &Context<Self>,
    ) -> Task<Result<(), SharedString>> {
        // Before its token is kept: one with its id would lose its own.
        if let Err(error) = self.can_add(&connection) {
            return Task::ready(Err(error));
        }
        let vault = Arc::clone(&self.setup.vault);
        cx.spawn(async move |store, cx| {
            if let Some(token) = token {
                let name = account(&connection.id, TokenUse::Read);
                off_the_ui(&vault, move |vault| vault.set(name, token))
                    .await
                    .map_err(|error| keychain(&error))?;
            }
            store
                .update(cx, |store, cx| {
                    store.change(|file| file.add_connection(&connection), cx)
                })
                // Gone: Gargouille is closing.
                .unwrap_or(Ok(()))
        })
    }

    /// Keeps `token` as connection `id`'s, the one it reads with or acts with; the engine is to
    /// start again on it. Given up when the task is dropped.
    pub(crate) fn keep_token(
        &self,
        id: &str,
        usage: TokenUse,
        token: String,
        cx: &Context<Self>,
    ) -> Task<Result<(), SharedString>> {
        let (vault, name) = (Arc::clone(&self.setup.vault), account(id, usage));
        cx.spawn(async move |store, cx| {
            off_the_ui(&vault, move |vault| vault.set(name, token))
                .await
                .map_err(|error| keychain(&error))?;
            let _ = store.update(cx, Self::changed);
            Ok(())
        })
    }

    /// Removes connection `id`, its feeds and both its tokens.
    ///
    /// # Errors
    ///
    /// As [`Self::change`].
    pub(crate) fn remove(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.change(|file| file.remove_connection(id), cx)?;
        self.checks.remove(id);
        self.checking.remove(id);
        let key = format!("connection/{id}");
        if self.removing.contains_key(&key) {
            // Already going.
            return Ok(());
        }
        let vault = Arc::clone(&self.setup.vault);
        let (id, task_key) = (id.to_owned(), key.clone());
        let task = cx.spawn(async move |store, cx| {
            // Both tokens go: nothing is left in the keychain for a connection that is gone.
            for usage in [TokenUse::Read, TokenUse::Write] {
                let name = account(&id, usage);
                if let Err(error) = off_the_ui(&vault, move |vault| vault.delete(name)).await {
                    tracing::warn!("cannot remove a token of {id}: {error}");
                }
            }
            let _ = store.update(cx, |store, cx| {
                store.removing.remove(&task_key);
                cx.notify();
            });
        });
        self.removing.insert(key, task);
        Ok(())
    }

    /// Removes connection `id`'s write token: it acts with its read token again.
    pub(crate) fn remove_write_token(&mut self, id: &str, cx: &mut Context<Self>) -> Changing {
        let key = format!("write/{id}");
        if self.removing.contains_key(&key) {
            // Already going.
            return at_once(Ok(()));
        }
        let (vault, name) = (Arc::clone(&self.setup.vault), account(id, TokenUse::Write));
        let (answer, answered) = oneshot::channel();
        let task_key = key.clone();
        let task = cx.spawn(async move |store, cx| {
            let removed = off_the_ui(&vault, move |vault| vault.delete(name)).await;
            let _ = store.update(cx, |store, cx| {
                store.removing.remove(&task_key);
                if removed.is_ok() {
                    store.changed(cx);
                }
            });
            let _ = answer.send(removed.map_err(|error| keychain(&error)));
        });
        self.removing.insert(key, task);
        unless_lost(answered, Ok(()))
    }

    /// Hides connection `connection`'s default view `view` (#420), or shows it again.
    ///
    /// # Errors
    ///
    /// As [`Self::change`].
    pub(crate) fn set_view_hidden(
        &mut self,
        connection: &str,
        view: &str,
        hidden: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        self.change(|file| file.set_view_hidden(connection, view, hidden), cx)
            .map(drop)
    }

    /// Removes feed `id`; its connection stays.
    ///
    /// # Errors
    ///
    /// As [`Self::change`].
    pub(crate) fn remove_feed(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.change(|file| file.remove_feed(id), cx).map(drop)
    }
}

/// What the keychain refused, as the user is told.
fn keychain(error: &str) -> SharedString {
    format!("{}: {error}", text("settings.error.keychain")).into()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::super::fixture::{Memory, setup};
    use super::*;

    /// A store with no engine, its files in a folder of the test's own, removed with it.
    struct Fixture {
        folder: PathBuf,
        vault: Arc<Memory>,
        store: Entity<ConnectionsStore>,
        /// How many times the engine was to start again.
        restarts: Rc<Cell<usize>>,
        _restarts: Subscription,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Fixture {
        /// `name`: the test's, no other's.
        fn new(name: &str, cx: &mut TestAppContext) -> Self {
            // The keychain answers from a thread of its own.
            cx.executor().allow_parking();
            let folder = std::env::temp_dir().join(format!("gargouille-connections-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let vault = Arc::new(Memory::default());
            let setup = Arc::new(setup(&folder, &vault));
            let store = cx.new(|cx| ConnectionsStore::new(setup, cx));
            let restarts = Rc::new(Cell::new(0));
            let counted = Rc::clone(&restarts);
            let subscription =
                cx.update(|cx| cx.subscribe(&store, move |_, EngineFilesChanged, _| counted.set(counted.get() + 1)));
            Self {
                folder,
                vault,
                store,
                restarts,
                _restarts: subscription,
            }
        }

        fn add(&self, token: &str, cx: &mut TestAppContext) -> Task<Result<(), SharedString>> {
            let token = Some(token.to_owned());
            self.store.update(cx, |store, cx| store.add(connection(), token, cx))
        }

        /// Makes `sources.toml` one that cannot be read, nor changed.
        fn break_file(&self) {
            std::fs::write(self.folder.join("sources.toml"), "not = [toml").unwrap();
        }
    }

    fn connection() -> NewConnection {
        NewConnection {
            id: "forge".into(),
            kind: "github".into(),
            url: "https://github.example.com".into(),
            auth: Auth::Token,
            options: Vec::new(),
        }
    }

    fn name(usage: TokenUse) -> String {
        account("forge", usage)
    }

    #[gpui_kit::test]
    async fn a_connection_added_has_its_token_kept_and_the_engine_starts_again(cx: &mut TestAppContext) {
        let connections = Fixture::new("added", cx);
        assert_eq!(connections.add("s3cret", cx).await, Ok(()));
        cx.run_until_parked();
        assert_eq!(
            connections.vault.holds(&name(TokenUse::Read)).as_deref(),
            Some("s3cret")
        );
        assert_eq!(connections.restarts.get(), 1);
        connections
            .store
            .read_with(cx, |store, _| assert!(store.get("forge").is_some()));
    }

    #[gpui_kit::test]
    async fn a_connection_whose_id_is_taken_leaves_the_others_token(cx: &mut TestAppContext) {
        let connections = Fixture::new("taken", cx);
        connections.add("first", cx).await.unwrap();
        assert!(connections.add("second", cx).await.is_err());
        cx.run_until_parked();
        assert_eq!(connections.vault.holds(&name(TokenUse::Read)).as_deref(), Some("first"));
        assert_eq!(connections.restarts.get(), 1, "nothing changed");
    }

    #[gpui_kit::test]
    async fn a_connection_removed_leaves_no_token(cx: &mut TestAppContext) {
        let connections = Fixture::new("removed", cx);
        connections.add("read", cx).await.unwrap();
        let kept = connections.store.update(cx, |store, cx| {
            store.keep_token("forge", TokenUse::Write, "write".into(), cx)
        });
        kept.await.unwrap();
        connections
            .store
            .update(cx, |store, cx| store.remove("forge", cx))
            .unwrap();
        for _ in 0..500 {
            cx.run_until_parked();
            if connections.store.read_with(cx, |store, _| store.removing.is_empty()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(connections.vault.holds(&name(TokenUse::Read)), None);
        assert_eq!(connections.vault.holds(&name(TokenUse::Write)), None);
        connections
            .store
            .read_with(cx, |store, _| assert!(store.get("forge").is_none()));
    }

    #[gpui_kit::test]
    async fn a_write_token_the_keychain_keeps_says_so(cx: &mut TestAppContext) {
        let connections = Fixture::new("locked", cx);
        connections.add("read", cx).await.unwrap();
        *connections.vault.locked.lock().unwrap() = true;
        let removed = connections
            .store
            .update(cx, |store, cx| store.remove_write_token("forge", cx));
        assert!(removed.await.is_err_and(|why| why.contains("locked")));
        cx.run_until_parked();
        assert_eq!(connections.restarts.get(), 1, "only as it was added");
    }

    #[gpui_kit::test]
    async fn a_change_that_cannot_be_saved_says_why_and_changes_nothing(cx: &mut TestAppContext) {
        let connections = Fixture::new("unsaved", cx);
        connections.add("read", cx).await.unwrap();
        connections.break_file();
        connections.store.update(cx, |store, cx| {
            assert!(store.remove("forge", cx).is_err());
            assert!(store.get("forge").is_some(), "as last read");
        });
        cx.run_until_parked();
        assert_eq!(connections.restarts.get(), 1);
        assert!(connections.vault.holds(&name(TokenUse::Read)).is_some());
    }
}
