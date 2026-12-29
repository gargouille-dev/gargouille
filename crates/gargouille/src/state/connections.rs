//! What Gargouille knows of the connections: `sources.toml` (them and their feeds), which of their
//! tokens the keychain holds, who each token signs in as, and what the running engine says of
//! them. A change is written to the file or the keychain, then the running engine takes it
//! ([`Engine::set_sources`], [`Engine::token_changed`]); when none runs, one is to be tried on it
//! ([`SourcesUntaken`]).
//!
//! It knows no window: what goes wrong is what a change returns, for its caller to say.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::{LocalBoxFuture, Shared};
use gargouille_engine::{
    ConnectionCheck, ConnectionStatus, Engine, Handle, NewConnection, SourcesConfig, SourcesFile, account,
};
use gargouille_model::Timestamp;
use gargouille_source::{Account, Auth, ConnectionConfig, FeedConfig, SourceKind, TokenUse};
use gpui_kit::{App, AsyncApp, Context, Entity, EventEmitter, SharedString, Subscription, Task};

use super::changing::{Changing, Turns};
use super::{Bridge, SyncStatus};
use crate::config::setup::{Vault, off_the_ui};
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

/// The connections changed and no engine runs to take them: it could not start on what the files
/// said, and may on what they say now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SourcesUntaken;

/// Resolves once the engine took the changes given to it, for all who wait.
type Taken = Shared<LocalBoxFuture<'static, ()>>;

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
    /// The last changes, being taken by the engine: what is asked of it meanwhile waits for them, or
    /// it would be answered by the connection as it was.
    taken: Taken,
    /// Waiting for them, to say so when the engine does not take one.
    taking: Option<Task<()>>,
    /// The checks in flight, by connection; a new one replaces (cancels) the last.
    checking: HashMap<String, Task<()>>,
    /// Looking up which tokens are stored.
    lookup: Option<Task<()>>,
    /// What changes a connection and its tokens, by its id: one after the other. Another's does not
    /// wait for it: the keychain may be asking the user.
    turns: HashMap<String, Turns>,
    /// Following the running engine's status.
    status_changes: Option<Subscription>,
}

impl EventEmitter<SourcesUntaken> for ConnectionsStore {}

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
            taken: nothing_taken(),
            taking: None,
            checks: HashMap::new(),
            checking: HashMap::new(),
            lookup: None,
            turns: HashMap::new(),
            status_changes: None,
        };
        store.reload(cx);
        store
    }

    /// The engine started (`bridge` is on it), or was let go of. It reads `sources.toml` as it starts:
    /// so does the store. What was asked of it goes with it.
    pub(crate) fn set_engine(&mut self, bridge: Option<Entity<Bridge>>, cx: &mut Context<Self>) {
        self.bridge = bridge;
        if self.bridge.is_some() {
            let sources = read(&self.setup);
            // Changed by hand: the tokens of the ones it has now are looked up. The keychain is
            // not asked again for the same ones.
            if sources != self.sources {
                self.sources = sources;
                self.look_up(cx);
            }
        }
        self.status_changes = self
            .status(cx)
            .cloned()
            .map(|status| cx.observe(&status, |_, _, cx| cx.notify()));
        self.taken = nothing_taken();
        self.taking = None;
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
        self.sources = read(&self.setup);
        self.look_up(cx);
        cx.notify();
    }

    /// Looks up which tokens of the connections are stored.
    fn look_up(&mut self, cx: &mut Context<Self>) {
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
    }

    /// `sources.toml` changed, or a token `of` a connection: read again, and taken by the engine. Who
    /// a connection that changed signs in as is to be asked again.
    fn changed(&mut self, of: Option<&str>, cx: &mut Context<Self>) {
        let before = self.all().to_vec();
        self.reload(cx);
        let unchanged: HashSet<String> = before
            .iter()
            .filter(|was| of != Some(was.id.as_str()) && self.get(&was.id).is_some_and(|now| now.connects_as(was)))
            .map(|was| was.id.clone())
            .collect();
        self.checks.retain(|id, _| unchanged.contains(id));
        self.checking.retain(|id, _| unchanged.contains(id));
        let Some(engine) = self.engine(cx) else {
            cx.emit(SourcesUntaken);
            return;
        };
        // Both given now, in the order of the changes. A file that cannot be read changes nothing:
        // the engine goes on with what it said last.
        let given = [
            self.sources
                .as_ref()
                .ok()
                .map(|sources| engine.set_sources(sources.clone())),
            of.map(|id| engine.token_changed(id.to_owned())),
        ];
        let before = self.taken.clone();
        self.taken = async move {
            before.await;
            for given in given.into_iter().flatten() {
                if let Err(error) = given.await {
                    tracing::warn!("the engine did not take the connections: {error}");
                }
            }
        }
        .boxed_local()
        .shared();
        // The one it replaces waited for those before, as it does.
        let taken = self.taken.clone();
        self.taking = Some(cx.spawn(async move |_, _| taken.await));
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
        let (key, taken) = (id.to_owned(), self.taken.clone());
        let task = cx.spawn(async move |store, cx| {
            taken.await;
            let call = engine.account(key.clone());
            // The answer only: nothing here keeps the engine.
            drop(engine);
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

    /// Asks who each connection with a token (or `only` this one) signs in as, once, and again after it
    /// changed: what shows the login and whether it can act asks for it.
    pub(crate) fn check_once(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        if self.bridge.is_none() {
            return;
        }
        let unasked: Vec<String> = self
            .all()
            .iter()
            .filter(|connection| only.is_none_or(|only| only == connection.id))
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

    /// Changes `sources.toml` with `change` and saves it; the engine takes it.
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
        self.changed(None, cx);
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

    /// Does `work` in connection `id`'s turn: a token written while another change removes it, or its
    /// connection, would be lost, or left with nothing to use it.
    fn in_turn(
        &mut self,
        id: &str,
        work: impl AsyncFnOnce(Entity<Self>, &mut AsyncApp) -> Result<(), SharedString> + 'static,
        cx: &Context<Self>,
    ) -> Changing {
        // Never answered: Gargouille is closing.
        self.turns.entry(id.to_owned()).or_default().take(work, Ok(()), cx)
    }

    /// Adds `connection` to `sources.toml` once its `token`, if it has one, is in the keychain: no
    /// connection is ever without its token. When the file cannot be saved, the keychain gets back
    /// what it held.
    pub(crate) fn add(&mut self, connection: NewConnection, token: Option<String>, cx: &mut Context<Self>) -> Changing {
        let vault = Arc::clone(&self.setup.vault);
        let id = connection.id.clone();
        self.in_turn(
            &id,
            async move |store, cx| {
                // As the file is now, before its token is kept: one with its id would lose its own.
                store.read_with(cx, |store, _| store.can_add(&connection))?;
                let name = account(&connection.id, TokenUse::Read);
                let held = match token {
                    Some(token) => Some(replace(&vault, &name, token).await?),
                    None => None,
                };
                let added = store.update(cx, |store, cx| {
                    store.change(|file| file.add_connection(&connection), cx)
                });
                if let (Err(_), Some(held)) = (&added, held) {
                    // The keychain as it was.
                    let _ = match held {
                        Some(old) => off_the_ui(&vault, move |vault| vault.set(name, old)).await,
                        None => off_the_ui(&vault, move |vault| vault.delete(name)).await,
                    };
                }
                added
            },
            cx,
        )
    }

    /// Keeps `token` as connection `id`'s, the one it reads with or acts with; the engine takes it.
    pub(crate) fn keep_token(&mut self, id: &str, usage: TokenUse, token: String, cx: &mut Context<Self>) -> Changing {
        let vault = Arc::clone(&self.setup.vault);
        let of = id.to_owned();
        self.in_turn(
            id,
            async move |store, cx| {
                // Removed before its turn came: nothing would use the token, nor remove it.
                if store.read_with(cx, |store, _| store.get(&of).is_none()) {
                    return Err(text("settings.connection.gone"));
                }
                let name = account(&of, usage);
                off_the_ui(&vault, move |vault| vault.set(name, token))
                    .await
                    .map_err(|error| keychain("settings.error.keychain", &error))?;
                store.update(cx, |store, cx| store.changed(Some(&of), cx));
                Ok(())
            },
            cx,
        )
    }

    /// Removes connection `id` and its feeds, then both its tokens: nothing is left in the keychain
    /// for a connection that is gone.
    pub(crate) fn remove(&mut self, id: &str, cx: &mut Context<Self>) -> Changing {
        let vault = Arc::clone(&self.setup.vault);
        let of = id.to_owned();
        self.in_turn(
            id,
            async move |store, cx| {
                store.update(cx, |store, cx| {
                    store.change(|file| file.remove_connection(&of), cx)?;
                    store.checks.remove(&of);
                    store.checking.remove(&of);
                    cx.notify();
                    Ok::<_, SharedString>(())
                })?;
                let mut forgotten = Ok(());
                for usage in [TokenUse::Read, TokenUse::Write] {
                    let name = account(&of, usage);
                    // One left does not keep the other.
                    if let Err(error) = off_the_ui(&vault, move |vault| vault.delete(name)).await {
                        forgotten = Err(keychain("settings.error.token_left", &error));
                    }
                }
                forgotten
            },
            cx,
        )
    }

    /// Removes connection `id`'s write token: it acts with its read token again.
    pub(crate) fn remove_write_token(&mut self, id: &str, cx: &mut Context<Self>) -> Changing {
        let vault = Arc::clone(&self.setup.vault);
        let (of, name) = (id.to_owned(), account(id, TokenUse::Write));
        self.in_turn(
            id,
            async move |store, cx| {
                let asked = name.clone();
                if off_the_ui(&vault, move |vault| vault.has(asked)).await == Ok(false) {
                    // Gone already: nothing changes.
                    return Ok(());
                }
                off_the_ui(&vault, move |vault| vault.delete(name))
                    .await
                    .map_err(|error| keychain("settings.error.token_left", &error))?;
                store.update(cx, |store, cx| store.changed(Some(&of), cx));
                Ok(())
            },
            cx,
        )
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

/// No change is being taken.
fn nothing_taken() -> Taken {
    std::future::ready(()).boxed_local().shared()
}

/// What `setup`'s `sources.toml` says, or why it cannot be read.
fn read(setup: &Setup) -> Result<SourcesConfig, SharedString> {
    SourcesConfig::load(&setup.sources).map_err(|error| error.to_string().into())
}

/// Keeps `token` under `name` in `vault`; what it held before.
async fn replace(vault: &Arc<dyn Vault>, name: &str, token: String) -> Result<Option<String>, SharedString> {
    let refused = |error: String| keychain("settings.error.keychain", &error);
    let (aside, written) = (name.to_owned(), name.to_owned());
    let held = off_the_ui(vault, move |vault| vault.read(aside))
        .await
        .map_err(refused)?;
    off_the_ui(vault, move |vault| vault.set(written, token))
        .await
        .map_err(refused)?;
    Ok(held)
}

/// What the keychain refused, as the user is told: what did not happen (`key`), then why.
fn keychain(key: &str, error: &str) -> SharedString {
    format!("{}: {error}", text(key)).into()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::super::fixture::{Memory, engine, setup};
    use super::*;

    /// A store with no engine, its files in a folder of the test's own, removed with it.
    struct Fixture {
        folder: PathBuf,
        vault: Arc<Memory>,
        store: Entity<ConnectionsStore>,
        /// How many times no engine took a change.
        untaken: Rc<Cell<usize>>,
        _untaken: Subscription,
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
            let untaken = Rc::new(Cell::new(0));
            let counted = Rc::clone(&untaken);
            let subscription =
                cx.update(|cx| cx.subscribe(&store, move |_, SourcesUntaken, _| counted.set(counted.get() + 1)));
            Self {
                folder,
                vault,
                store,
                untaken,
                _untaken: subscription,
            }
        }

        fn add(&self, token: &str, cx: &mut TestAppContext) -> Changing {
            let token = Some(token.to_owned());
            self.store.update(cx, |store, cx| store.add(connection(), token, cx))
        }

        fn remove(&self, cx: &mut TestAppContext) -> Changing {
            self.store.update(cx, |store, cx| store.remove("forge", cx))
        }

        fn keep(&self, usage: TokenUse, token: &str, cx: &mut TestAppContext) -> Changing {
            let token = token.to_owned();
            self.store
                .update(cx, |store, cx| store.keep_token("forge", usage, token, cx))
        }

        /// What the keychain keeps for the connection: its read token, its write token.
        fn kept(&self) -> [Option<String>; 2] {
            [TokenUse::Read, TokenUse::Write].map(|usage| self.vault.holds(&account("forge", usage)))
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

    #[gpui_kit::test]
    async fn a_connection_added_has_its_token_kept_and_an_engine_is_to_be_tried(cx: &mut TestAppContext) {
        let connections = Fixture::new("added", cx);
        assert_eq!(connections.add("s3cret", cx).await, Ok(()));
        cx.run_until_parked();
        assert_eq!(connections.kept(), [Some("s3cret".into()), None]);
        assert_eq!(connections.untaken.get(), 1);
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
        assert_eq!(connections.kept(), [Some("first".into()), None]);
        assert_eq!(connections.untaken.get(), 1, "nothing changed");
    }

    #[gpui_kit::test]
    async fn a_connection_removed_leaves_no_token(cx: &mut TestAppContext) {
        let connections = Fixture::new("removed", cx);
        connections.add("read", cx).await.unwrap();
        connections.keep(TokenUse::Write, "write", cx).await.unwrap();
        assert_eq!(connections.remove(cx).await, Ok(()));
        assert_eq!(connections.kept(), [None, None]);
        connections
            .store
            .read_with(cx, |store, _| assert!(store.get("forge").is_none()));
    }

    #[gpui_kit::test]
    async fn a_token_left_by_a_connection_removed_is_said(cx: &mut TestAppContext) {
        let connections = Fixture::new("token-left", cx);
        connections.add("read", cx).await.unwrap();
        *connections.vault.locked.lock().unwrap() = true;
        assert!(connections.remove(cx).await.is_err_and(|why| why.contains("locked")));
        connections.store.read_with(cx, |store, _| {
            assert!(store.get("forge").is_none(), "gone all the same");
        });
    }

    /// The dialog closed while the keychain is asked: its token and its connection go together.
    #[gpui_kit::test]
    async fn a_connection_nobody_waits_for_is_added_to_its_end(cx: &mut TestAppContext) {
        let connections = Fixture::new("left", cx);
        drop(connections.add("first", cx));
        drop(connections.keep(TokenUse::Read, "second", cx));
        // The next in turn: done once those before are.
        connections.keep(TokenUse::Write, "write", cx).await.unwrap();
        cx.run_until_parked();
        assert_eq!(connections.kept(), [Some("second".into()), Some("write".into())]);
        assert_eq!(connections.untaken.get(), 3, "an engine is to be tried on each");
    }

    /// The keychain is slow to remove the first one's token: the second one's stays.
    #[gpui_kit::test]
    async fn a_connection_added_again_while_it_is_removed_keeps_its_token(cx: &mut TestAppContext) {
        let connections = Fixture::new("again", cx);
        connections.add("old", cx).await.unwrap();
        let (let_go, held) = std::sync::mpsc::channel();
        *connections.vault.held.lock().unwrap() = Some(held);
        let (removed, added) = (connections.remove(cx), connections.add("new", cx));
        let_go.send(()).unwrap();
        assert_eq!((removed.await, added.await), (Ok(()), Ok(())));
        assert_eq!(connections.kept(), [Some("new".into()), None]);
    }

    #[gpui_kit::test]
    async fn a_token_for_a_connection_removed_meanwhile_is_not_kept(cx: &mut TestAppContext) {
        let connections = Fixture::new("meanwhile", cx);
        connections.add("read", cx).await.unwrap();
        let (removed, kept) = (connections.remove(cx), connections.keep(TokenUse::Write, "write", cx));
        assert_eq!(removed.await, Ok(()));
        assert!(kept.await.is_err());
        assert_eq!(connections.kept(), [None, None]);
    }

    /// The file changes by hand while the keychain is asked: the connection is not added, and the
    /// keychain is as it was.
    #[gpui_kit::test]
    async fn a_connection_the_file_cannot_take_leaves_the_keychain_as_it_was(cx: &mut TestAppContext) {
        for before in [None, Some("older")] {
            let connections = Fixture::new("restored", cx);
            if let Some(older) = before {
                let name = account("forge", TokenUse::Read);
                Vault::set(&*connections.vault, name, older.into()).await.unwrap();
            }
            let file = connections.folder.join("sources.toml");
            *connections.vault.on_set.lock().unwrap() =
                Some(Box::new(move || std::fs::write(&file, "not = [toml").unwrap()));
            assert!(connections.add("s3cret", cx).await.is_err());
            assert_eq!(connections.kept(), [before.map(str::to_owned), None]);
        }
    }

    #[gpui_kit::test]
    async fn only_the_connection_shown_is_asked_who_it_signs_in_as(cx: &mut TestAppContext) {
        let connections = Fixture::new("only", cx);
        connections.add("read", cx).await.unwrap();
        let other = NewConnection {
            id: "other".into(),
            ..connection()
        };
        let added = connections
            .store
            .update(cx, |store, cx| store.add(other, Some("read".into()), cx));
        added.await.unwrap();
        let bridge = cx.update(|cx| Bridge::new(engine(&connections.folder, &connections.vault), cx));
        connections.store.update(cx, |store, cx| {
            store.set_engine(Some(bridge), cx);
            store.check_once(Some("forge"), cx);
            assert!(store.check_of("forge").is_some() && store.check_of("other").is_none());
        });
    }

    /// The running engine takes each change, and who a token signs in as is asked of the connection
    /// as it is then: what was said of the last token goes.
    #[gpui_kit::test]
    async fn the_engine_that_runs_takes_what_changes(cx: &mut TestAppContext) {
        let connections = Fixture::new("taken", cx);
        let engine = engine(&connections.folder, &connections.vault);
        let bridge = cx.update(|cx| Bridge::new(Arc::clone(&engine), cx));
        connections
            .store
            .update(cx, |store, cx| store.set_engine(Some(bridge), cx));
        let taken = async |cx: &mut TestAppContext| {
            let taken = connections.store.read_with(cx, |store, _| store.taken.clone());
            taken.await;
            engine.connections().into_iter().map(|it| it.id).collect::<Vec<_>>()
        };

        connections.add("read", cx).await.unwrap();
        assert_eq!(taken(cx).await, ["forge"]);
        let checked = |cx: &TestAppContext| {
            connections
                .store
                .read_with(cx, |store, _| store.check_of("forge").is_some())
        };
        connections
            .store
            .update(cx, |store, cx| store.check_once(Some("forge"), cx));
        assert!(checked(cx));
        connections.keep(TokenUse::Read, "other", cx).await.unwrap();
        assert!(!checked(cx), "to be asked again");
        connections.remove(cx).await.unwrap();
        assert_eq!(taken(cx).await, Vec::<String>::new());
        assert_eq!(connections.untaken.get(), 0);
    }

    /// A default view hidden connects nothing again: who the token signs in as stays known. And each
    /// change is followed to its end, whoever asks.
    #[gpui_kit::test]
    async fn a_view_hidden_asks_nobody_again(cx: &mut TestAppContext) {
        let connections = Fixture::new("hidden", cx);
        connections.add("read", cx).await.unwrap();
        let bridge = cx.update(|cx| Bridge::new(engine(&connections.folder, &connections.vault), cx));
        connections.store.update(cx, |store, cx| {
            store.set_engine(Some(bridge), cx);
            store.check_once(Some("forge"), cx);
            store.set_view_hidden("forge", "mine", true, cx).unwrap();
            assert!(store.check_of("forge").is_some());
        });
        for _ in 0..200 {
            cx.run_until_parked();
            if connections.store.read_with(cx, |store, _| store.taken.peek().is_some()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("nobody waited for the engine to take it");
    }

    #[gpui_kit::test]
    fn an_engine_started_has_the_connections_of_the_file(cx: &mut TestAppContext) {
        let connections = Fixture::new("started", cx);
        std::fs::write(
            connections.folder.join("sources.toml"),
            "version = 1\n\n[[connection]]\nid = \"by-hand\"\nkind = \"github\"\nurl = \"https://github.example.com\"\nauth = \"none\"\n",
        )
        .unwrap();
        let bridge = cx.update(|cx| Bridge::new(engine(&connections.folder, &connections.vault), cx));
        connections.store.update(cx, |store, cx| {
            assert!(store.get("by-hand").is_none());
            store.set_engine(Some(bridge), cx);
            assert!(store.get("by-hand").is_some());
        });
    }

    #[gpui_kit::test]
    async fn a_write_token_the_keychain_keeps_says_so(cx: &mut TestAppContext) {
        let connections = Fixture::new("locked", cx);
        connections.add("read", cx).await.unwrap();
        connections.keep(TokenUse::Write, "write", cx).await.unwrap();
        *connections.vault.locked.lock().unwrap() = true;
        let removed = connections
            .store
            .update(cx, |store, cx| store.remove_write_token("forge", cx));
        assert!(removed.await.is_err_and(|why| why.contains("locked")));
        cx.run_until_parked();
        assert_eq!(connections.untaken.get(), 2, "only as they were kept");
    }

    #[gpui_kit::test]
    async fn a_change_that_cannot_be_saved_says_why_and_changes_nothing(cx: &mut TestAppContext) {
        let connections = Fixture::new("unsaved", cx);
        connections.add("read", cx).await.unwrap();
        connections.break_file();
        assert!(connections.remove(cx).await.is_err());
        connections
            .store
            .read_with(cx, |store, _| assert!(store.get("forge").is_some(), "as last read"));
        cx.run_until_parked();
        assert_eq!(connections.untaken.get(), 1);
        assert!(connections.kept()[0].is_some());
    }
}
