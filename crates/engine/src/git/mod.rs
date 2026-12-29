//! Sessions working in git: a session's worktree, created from a clone (at a pull or merge
//! request's head, at the repository's default branch, or the clone itself), snapshotted at the
//! end of each turn and when its background work ends while idle (each snapshot written published
//! as a [`Changed::Snapshot`](crate::Changed::Snapshot)), removed with its session when Gargouille
//! created it (never the clone);
//! pushing its branch and opening a pull or merge request on the user's click, logged like every
//! write; the items a turn worked on offered for linking.
//!
//! Git runs as a subprocess (`process`): no git library. Gargouille's own git operations that talk
//! to a forge (a clone, a fetch, a push) get the connection's token in their environment only,
//! never the agent (whose environment is Gargouille's, which holds no token: the tokens are read
//! from the keychain into memory). Clones and worktrees live under a root of their own
//! ([`GitOptions::root`]): `clones/<connection>/<repository>` and `worktrees/<name>`.
//!
//! - `process`: running git, the token in its environment, what it says redacted;
//! - `repo`: worktrees, fetching, pushing, cloning;
//! - `snapshot`: snapshots under `refs/gargouille/<session>/<n>` and diffs between them;
//! - `background`: snapshots when an idle session's background work ends (ACP v2);
//! - `links`: what a turn worked on, found;
//! - `clones`: the clones already on this machine, the user's and Gargouille's own, matched to
//!   the connections' repositories, for a new session to work in.
//!
//! Each session's git work is one at a time (a lock per session): a turn's end (its snapshot, its
//! links) is done before the next turn starts, and before its snapshots or links are read; so is
//! a snapshot when background work ends ([`Watcher`]).

mod background;
pub(crate) mod clones;
pub(crate) mod links;
mod process;
mod repo;
mod snapshot;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use gargouille_model::agent::{
    LinkFound, LinkState, ListedRepository, LocalClone, OpenChange, PushOptions, Pushed, RepositoryChoice,
    RepositoryList, SessionKey, SessionLink, Snapshot, SnapshotPoint, UnsavedWork, Update, Worktree, WorktreeAt,
    WorktreeRequest,
};
use gargouille_model::{ItemKey, Timestamp};
use gargouille_source::{Auth, ChangeRequest, ConnectionConfig, GitAccess, Secrets as _, SourceKind, TokenUse};
use gargouille_store::Origin;

use self::links::Worked;
use self::process::{Credentials, Git};
use crate::tokens::Tokens;
use crate::{Engine, Error, Handle, Result, Shared};

/// How Gargouille runs git, and where its clones and worktrees go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOptions {
    /// Where Gargouille's clones (`clones/`) and sessions' worktrees (`worktrees/`) go: the app's
    /// data directory.
    pub root: PathBuf,
    /// The git program; `None`: `git`, found on `PATH`.
    pub program: Option<PathBuf>,
    /// Added to the environment of every git process Gargouille runs: tests keep the user's
    /// configuration out with it. Never a token.
    pub environment: Vec<(String, String)>,
    /// Where the user's own clones are looked for ([`Engine::local_clones`]): none by default;
    /// the app gives `settings.toml`'s, else [`default_clone_roots`](clones::default_clone_roots).
    pub clone_roots: Vec<PathBuf>,
}

impl GitOptions {
    /// Clones and worktrees under `root`, `git` found on `PATH`.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            program: None,
            environment: Vec::new(),
            clone_roots: Vec::new(),
        }
    }
}

/// The engine's git: how it runs, the tokens of the connections it reaches, and a lock per
/// session.
pub(crate) struct Worktrees {
    git: Git,
    /// Absolute.
    root: PathBuf,
    /// The tokens of the connections whose kind Gargouille's git reaches, read once when
    /// connecting.
    tokens: RwLock<HashMap<String, Arc<Tokens>>>,
    /// One git work at a time per session.
    locks: Mutex<HashMap<SessionKey, Arc<tokio::sync::Mutex<()>>>>,
    /// One clone at a time.
    cloning: tokio::sync::Mutex<()>,
    /// The sessions whose background work ending is snapshotted.
    background: Arc<background::Background>,
    /// Names worktrees apart.
    next: AtomicU64,
    /// The clones on this machine, as last found.
    clones: clones::Clones,
    /// Held by a test: what the ends of turns do in the background waits.
    #[cfg(test)]
    ends: tokio::sync::RwLock<()>,
}

impl std::fmt::Debug for Worktrees {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worktrees")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Worktrees {
    pub(crate) fn new(options: GitOptions) -> Self {
        let root = std::path::absolute(&options.root).unwrap_or(options.root);
        Self {
            git: Git::new(options.program, options.environment, root.join("hooks-off")),
            root,
            tokens: RwLock::default(),
            locks: Mutex::default(),
            cloning: tokio::sync::Mutex::const_new(()),
            background: Arc::default(),
            next: AtomicU64::new(0),
            clones: clones::Clones::new(options.clone_roots),
            #[cfg(test)]
            ends: tokio::sync::RwLock::const_new(()),
        }
    }

    /// `connection` connected with `tokens`: kept when `kind` reaches its repositories with git.
    pub(crate) fn connected(&self, kind: &dyn SourceKind, connection: &ConnectionConfig, tokens: Tokens) {
        if connection.auth == Auth::Token && kind.git_access(connection).is_some() {
            self.tokens
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(connection.id.clone(), Arc::new(tokens));
        }
    }

    pub(crate) fn lock(&self, session: SessionKey) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(session)
                .or_default(),
        )
    }

    fn forget(&self, session: SessionKey) {
        self.locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
    }

    fn worktrees(&self) -> PathBuf {
        self.root.join("worktrees")
    }

    /// What the ends of turns do in the background waits until the guard is dropped, as other git
    /// work of the session would make it.
    #[cfg(test)]
    pub(crate) async fn hold_ends(&self) -> tokio::sync::RwLockWriteGuard<'_, ()> {
        self.ends.write().await
    }

    /// Background snapshots wait until released (tests).
    #[cfg(test)]
    pub(crate) fn hold_background(&self) {
        self.background.hold();
    }

    /// The background snapshots held go.
    #[cfg(test)]
    pub(crate) fn release_background(&self) {
        self.background.release();
    }

    /// No background snapshot waits, nor runs.
    #[cfg(test)]
    pub(crate) fn background_settled(&self) -> bool {
        self.background.settled()
    }

    /// The clones found are stale.
    #[cfg(test)]
    pub(crate) fn age_clones(&self) {
        self.clones.age();
    }

    /// Looking for clones may take `limit` (the unix tests: a git that never answers is a shell script).
    #[cfg(all(test, unix))]
    pub(crate) fn limit_clones(&self, limit: std::time::Duration) {
        self.clones.set_limit(limit);
    }

    /// How many background snapshots were attempted.
    #[cfg(test)]
    pub(crate) fn background_attempts(&self) -> usize {
        self.background.attempts()
    }

    /// A name no other worktree has.
    fn name(&self) -> String {
        format!("{}-{}", Timestamp::now().0, self.next.fetch_add(1, Ordering::Relaxed))
    }
}

/// A forge's repository, as Gargouille's git reaches it.
struct Forge {
    /// The kind's and the connection's: `github:github.com/acme/widget`, what writes are logged
    /// about.
    logged_as: String,
    /// Its URL.
    url: String,
    access: GitAccess,
    credentials: Option<Credentials>,
}

/// `repository` of `connection`, with its token for `usage`: [`Error::NotConnected`] when the
/// connection did not connect, or when it is authenticated by a token and has none for `usage`
/// (never reached unauthenticated instead). A public connection (`auth = "none"`) has none.
/// Once [`crate::ready`].
fn forge(shared: &Shared, connection: &str, repository: &str, usage: TokenUse) -> Result<Forge> {
    if !valid_repository(repository) {
        return Err(Error::Config(format!("{repository:?} is not a repository path")));
    }
    let config = shared
        .sources
        .connections
        .iter()
        .find(|config| config.id == connection)
        .ok_or_else(|| Error::NotConnected(connection.to_owned()))?;
    let kind = shared
        .kinds
        .iter()
        .find(|kind| kind.id() == config.kind)
        .ok_or_else(|| Error::NotConnected(connection.to_owned()))?;
    let access = kind
        .git_access(config)
        .ok_or_else(|| Error::Config(format!("Gargouille's git does not reach {connection:?}'s repositories")))?;
    // Connected, as a push requires too.
    shared.connector(connection)?;
    let token = match config.auth {
        Auth::Token => Some(
            shared
                .git
                .tokens
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(connection)
                .and_then(|tokens| tokens.token(connection, usage))
                .ok_or_else(|| Error::NotConnected(connection.to_owned()))?,
        ),
        Auth::None => None,
    };
    Ok(Forge {
        logged_as: format!(
            "{}:{}/{repository}",
            config.kind,
            crate::connection_host(&config.url).unwrap_or_default()
        ),
        credentials: token.map(|token| Credentials::new(&access, &access.clone_url(repository), &token)),
        url: access.clone_url(repository),
        access,
    })
}

/// A repository's path at a source: `acme/widget`, `group/sub/app`; nothing that leaves a folder.
fn valid_repository(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

/// Where a new session works, as `request` asks, `folder` being the clone: a new worktree under
/// the root at a pull or merge request's head or at the default branch (its fetch with the
/// connection's read token), or the clone itself. Nothing is stored yet; a start that fails
/// [`discard`]s it.
pub(crate) async fn prepare(shared: &Shared, folder: &Path, request: &WorktreeRequest) -> Result<Worktree> {
    let git = &shared.git.git;
    let clone = repo::top_level(git, folder).await?;
    let worktree = |path: PathBuf, branch: Option<String>, created: bool| Worktree {
        path,
        clone: clone.clone(),
        branch,
        created,
        connection: request.connection.clone(),
        repository: request.repository.clone(),
    };
    crate::ready(shared).await?;
    if request.at == WorktreeAt::Clone {
        // Checked as a forge's repository all the same: pushing and linking go through it.
        forge(shared, &request.connection, &request.repository, TokenUse::Read)?;
        return Ok(worktree(clone.clone(), None, false));
    }
    let forge = forge(shared, &request.connection, &request.repository, TokenUse::Read)?;
    let source = match request.at {
        WorktreeAt::Change(number) => forge.access.change_ref(number),
        WorktreeAt::DefaultBranch | WorktreeAt::Clone => {
            repo::default_branch(git, &clone, &forge.url, forge.credentials.as_ref()).await?
        }
    };
    let name = shared.git.name();
    let fetched = format!("refs/gargouille/fetch/{name}");
    let path = shared.git.worktrees().join(&name);
    let branch = format!("gargouille/{name}");
    tokio::fs::create_dir_all(shared.git.worktrees())
        .await
        .map_err(|error| Error::Git(format!("cannot create {}: {error}", shared.git.worktrees().display())))?;
    repo::fetch(git, &clone, &forge.url, &source, &fetched, forge.credentials.as_ref()).await?;
    let added = repo::add_worktree(git, &clone, &path, &branch, &fetched).await;
    // The branch holds it now: the fetch's ref is not left behind, whatever happened.
    if let Err(error) = repo::delete_refs(git, &clone, &fetched).await {
        tracing::warn!("cannot delete {fetched}: {error}");
    }
    let worktree = worktree(path, Some(branch), true);
    if let Err(error) = added {
        discard(shared, &worktree).await;
        return Err(error);
    }
    Ok(worktree)
}

/// A worktree [`prepare`]d for a session that did not start: removed, with its branch, when
/// Gargouille created it.
pub(crate) async fn discard(shared: &Shared, worktree: &Worktree) {
    if !worktree.created {
        return;
    }
    if let Err(error) = repo::remove_worktree(
        &shared.git.git,
        &shared.git.worktrees(),
        &worktree.clone,
        &worktree.path,
        worktree.branch.as_deref(),
    )
    .await
    {
        tracing::warn!(path = %worktree.path.display(), "cannot remove a worktree: {error}");
    }
}

/// Session `key` started in `worktree`: where it starts marked, the base of its snapshots.
pub(crate) async fn session_started(shared: &Shared, key: SessionKey, worktree: &Worktree) {
    let lock = shared.git.lock(key);
    let _held = lock.lock().await;
    if let Err(error) = snapshot::mark_base(&shared.git.git, &worktree.path, key).await {
        tracing::warn!(%key, "cannot mark where the session starts: {error}");
    }
}

/// What a turn's end needs: the session's worktree when it started, if it had one.
pub(crate) struct Turn {
    worktree: Option<Worktree>,
    /// Counted as running for background snapshots until its end, or until dropped.
    turning: background::Turning,
}

/// Session `key` starts a turn: once the previous turn's end is done, what its end needs.
pub(crate) async fn turn_starts(shared: &Shared, key: SessionKey) -> Turn {
    // A background snapshot waiting is cancelled: the turn's end snapshots the worktree. First,
    // so that this returning or not (dropped meanwhile), the turn stops counting once it goes.
    let turning = shared.git.background.turn_starts(key);
    let lock = shared.git.lock(key);
    let _held = lock.lock().await;
    let worktree = match shared.store(move |store| store.read(|r| r.session_worktree(key))).await {
        Ok(worktree) => worktree,
        Err(error) => {
            tracing::warn!(%key, "cannot read the session's worktree: {error}");
            None
        }
    };
    if let Some(worktree) = &worktree
        && let Err(error) = snapshot::mark_base(&shared.git.git, &worktree.path, key).await
    {
        // Marked when it started; but for a start that could not.
        tracing::warn!(%key, "cannot mark where the session starts: {error}");
    }
    Turn { worktree, turning }
}

/// Session `key`'s follow-up ended (what it told written): the items it worked
/// on offered for linking, as at a turn's end ([`turn_ended`]): in the background, this
/// returning once it holds the session's lock. Nothing for a session deleted meanwhile.
pub(crate) async fn follow_up_ended(shared: &Arc<Shared>, key: SessionKey) {
    match shared.store(move |store| store.read(|r| r.session(key))).await {
        Ok(Some(_)) => {}
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(%key, "cannot read the session: {error}");
            return;
        }
    }
    let worked = worked(shared, key).await;
    let held = shared.git.lock(key).lock_owned().await;
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let unread = offer_stored(&shared, key, &worked).await;
        drop(held);
        offer_unread(&shared, key, unread).await;
    });
}

/// Session `key`'s turn ended (its agent idle; what it told written): the items it `worked` on
/// ([`worked`]) offered for linking, its worktree snapshotted. Done in the background,
/// before anything else of the session's git work: this returns once it holds the session's lock.
pub(crate) async fn turn_ended(shared: &Arc<Shared>, key: SessionKey, turn: Turn, worked: Worked) {
    // Background work ending from now on is snapshotted after this one.
    turn.turning.end();
    let held = shared.git.lock(key).lock_owned().await;
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        #[cfg(test)]
        let _ = shared.git.ends.read().await;
        // First: a snapshot may take long.
        let unread = offer_stored(&shared, key, &worked).await;
        // Still its worktree: a session deleted meanwhile is left alone (its clone too).
        let worktree = match &turn.worktree {
            Some(worktree) => worktree_of(&shared, key).await.filter(|stored| stored == worktree),
            None => None,
        };
        if let Some(worktree) = &worktree {
            // Background work ending while idle is snapshotted the same way ([`Watcher`]).
            if let Err(error) = snapshot_locked(&shared, key, worktree).await {
                tracing::warn!(%key, "cannot snapshot the worktree: {error}");
            }
        }
        drop(held);
        offer_unread(&shared, key, unread).await;
    });
}

/// What session `key`'s agent did since the user's last message ([`links::worked`]): read as its work
/// ends, before anything that may take long: it may go on meanwhile, and what it does then is
/// offered when that ends. Nothing when it cannot be read, logged.
pub(crate) async fn worked(shared: &Shared, key: SessionKey) -> Worked {
    links::worked(shared, key).await.unwrap_or_else(|error| {
        tracing::warn!(%key, "cannot read what the agent worked on: {error}");
        Worked::default()
    })
}

/// Offers for linking what session `key`'s agent `worked` on: the pull or merge requests in its tool
/// calls, the items in its last message. What is left of that message is returned to
/// [`offer_unread`]: the items not stored, and all of a listing, only what it is about being
/// offered, told once the whole of it is read. The session's lock is held.
async fn offer_stored(shared: &Shared, key: SessionKey, worked: &Worked) -> links::Named {
    // What the session knows already uses up none of these few.
    let mut known = known_links(shared, key).await;
    let mut found = links::in_tool_calls(shared, worked, &known);
    // Offered already: not read from its source to tell what it is.
    known.extend(found.iter().cloned());
    let mut named = links::in_last_message(shared, worked, &known)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%key, "cannot find the items the agent named: {error}");
            links::Named::default()
        });
    if !named.listing {
        found.append(&mut named.stored);
    }
    suggest(shared, key, found).await;
    named
}

/// Offers what is left of `named` ([`offer_stored`]): those its source has, or the stacks among
/// them when it is a listing. The session's lock is not held: the next prompt does not wait for a
/// forge.
async fn offer_unread(shared: &Shared, key: SessionKey, named: links::Named) {
    let mut read = named.stored;
    for candidates in &named.unread {
        match crate::fetch::named(shared, candidates).await {
            Ok(item) => read.extend(item),
            Err(error) => tracing::debug!(%key, "cannot read an item the agent named: {error}"),
        }
    }
    if named.listing {
        read = links::work_of(read);
    }
    if read.is_empty() {
        return;
    }
    // Its source may name it otherwise (an issue moved to another repository).
    let known = known_links(shared, key).await;
    read.retain(|item| !known.contains(item));
    suggest(shared, key, read).await;
}

/// What session `key` knows already ([`links::known`]); nothing when it cannot be read, logged.
async fn known_links(shared: &Shared, key: SessionKey) -> std::collections::HashSet<ItemKey> {
    links::known(shared, key).await.unwrap_or_else(|error| {
        tracing::warn!(%key, "cannot read the session's links: {error}");
        std::collections::HashSet::new()
    })
}

/// Offers `items`, named by the agent, for linking to session `key`.
async fn suggest(shared: &Shared, key: SessionKey, items: Vec<ItemKey>) {
    if items.is_empty() {
        return;
    }
    let found: Vec<(ItemKey, LinkFound)> = items.into_iter().map(|item| (item, LinkFound::Named)).collect();
    let now = Timestamp::now();
    if let Err(error) = shared.write(move |w| w.suggest_links(key, &found, now)).await {
        tracing::warn!(%key, "cannot offer what the agent worked on: {error}");
    }
}

/// What the agent of a session working in a worktree tells about it, followed so that its
/// background work ending while idle is snapshotted (ACP v2), as at a turn's end: kept by the
/// agent's publisher, from when it is attached until it ends (dropped: what it listed is not known
/// any more).
pub(crate) struct Watcher {
    shared: Weak<Shared>,
    key: SessionKey,
    epoch: u64,
}

impl Watcher {
    /// Session `key`, working in a worktree, has a new agent: followed.
    pub(crate) fn new(shared: &Arc<Shared>, key: SessionKey) -> Self {
        Self {
            shared: Arc::downgrade(shared),
            key,
            epoch: shared.git.background.attached(key),
        }
    }

    /// The agent told `update` about the session, in order: the first ending of a batch starts
    /// its snapshot, after a while ([`background::DEBOUNCE`]).
    /// What cannot matter (most of what an agent streams) is let through first, without a look
    /// at the sessions followed.
    pub(crate) fn observed(&self, update: &Update) {
        if !background::concerns(update) {
            return;
        }
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let Some(batch) = shared.git.background.observed(self.key, self.epoch, update) else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(background_ended(shared, self.key, batch));
            }
            // No runtime (the engine stopping): the batch is dropped.
            Err(_) => {
                shared.git.background.due(self.key, batch.number());
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.git.background.detached(self.key, self.epoch);
        }
    }
}

/// Batch `batch` of background work ended in session `key`: after a while, its worktree
/// snapshotted under its lock, unless a turn started meanwhile (its end snapshots it), the agent
/// works (when it tells idle), or the session was deleted: cancelled, it returns at once.
async fn background_ended(shared: Arc<Shared>, key: SessionKey, mut batch: background::Batch) {
    let shared = &shared;
    if !shared.git.background.debounce(&mut batch).await {
        return;
    }
    // Its lock looked up while the batch waits: a session deleted meanwhile gets none again.
    let Some(lock) = shared
        .git
        .background
        .waiting(key, batch.number(), || shared.git.lock(key))
    else {
        return;
    };
    let _held = lock.lock().await;
    if !shared.git.background.due(key, batch.number()) {
        return;
    }
    let Some(worktree) = worktree_of(shared, key).await else {
        return;
    };
    shared.git.background.attempt();
    if let Err(error) = snapshot_locked(shared, key, &worktree).await {
        tracing::warn!(%key, "cannot snapshot the worktree after background work: {error}");
    }
}

/// Snapshots `worktree`, session `key`'s, its lock held: one written is published
/// ([`Changed::Snapshot`](crate::Changed::Snapshot)), before its lock goes (whoever reads the
/// snapshots after the change reads it).
async fn snapshot_locked(shared: &Shared, key: SessionKey, worktree: &Worktree) -> Result<Option<Snapshot>> {
    let taken = snapshot::take(&shared.git.git, &worktree.path, key).await?;
    if taken.is_some() {
        snapshot_published(shared, key).await;
    }
    Ok(taken)
}

/// Tells the frontends session `key` has a new snapshot: a change of no write, at the store's
/// current revision (nothing is recorded: a snapshot is a git ref).
async fn snapshot_published(shared: &Shared, key: SessionKey) {
    shared
        .publish_unrecorded(gargouille_store::Entity::Snapshot, key.0.to_string())
        .await;
}

/// Session `key`'s worktree, when it has one (it is about to be deleted).
pub(crate) async fn worktree_of(shared: &Shared, key: SessionKey) -> Option<Worktree> {
    shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%key, "cannot read the session's worktree: {error}");
            None
        })
}

/// Session `key` was deleted: its snapshots go, and its worktree with its branch when Gargouille
/// created it (never the clone). A failure is logged.
pub(crate) async fn session_deleted(shared: &Shared, key: SessionKey, worktree: Option<Worktree>) {
    // First: a background snapshot waiting does not take its lock again.
    shared.git.background.forget(key);
    let lock = shared.git.lock(key);
    let held = lock.lock().await;
    if let Some(worktree) = worktree {
        let git = &shared.git.git;
        if let Err(error) = repo::delete_refs(git, &worktree.clone, &snapshot::prefix(key)).await {
            tracing::warn!(%key, "cannot delete the session's snapshots: {error}");
        }
        discard(shared, &worktree).await;
    }
    drop(held);
    shared.git.forget(key);
}

/// What deleting session `key` would lose of its worktree, its lock held: `None` without a
/// worktree Gargouille created (the clone itself stays), one already gone, or nothing to lose.
async fn unsaved_work(shared: &Shared, key: SessionKey) -> Result<Option<UnsavedWork>> {
    let lock = shared.git.lock(key);
    let _held = lock.lock().await;
    let Some(worktree) = shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await?
    else {
        return Ok(None);
    };
    if !worktree.created || !worktree.path.exists() {
        return Ok(None);
    }
    let known = [snapshot::base_ref(key), snapshot::pushed_ref(key)];
    let work = repo::unsaved(&shared.git.git, &worktree.path, &known).await?;
    if work.is_empty() {
        return Ok(None);
    }
    // The branch it is on now: the agent may have made another, or left it on none.
    let branch = repo::current_branch(&shared.git.git, &worktree.path).await?;
    Ok(Some(UnsavedWork { branch, ..work }))
}

/// Session `key`'s worktree: [`Error::NoWorktree`] without one.
async fn required(shared: &Shared, key: SessionKey) -> Result<Worktree> {
    shared
        .store(move |store| store.read(|r| r.session_worktree(key)))
        .await?
        .ok_or(Error::NoWorktree(key))
}

/// Pushes session `key`'s worktree to `options.branch` with the connection's write token, then
/// opens a pull or merge request when asked, each logged; the one opened linked to the session.
async fn push(shared: Arc<Shared>, key: SessionKey, options: PushOptions) -> Result<Pushed> {
    let lock = shared.git.lock(key);
    let _held = lock.lock().await;
    let worktree = required(&shared, key).await?;
    let git = &shared.git.git;
    let branch = options.branch;
    if !repo::valid_branch(git, &worktree.path, &branch).await? {
        return Err(Error::Git(format!("{branch:?} is not a branch name")));
    }
    crate::ready(&shared).await?;
    let forge = forge(&shared, &worktree.connection, &worktree.repository, TokenUse::Write)?;
    let connector = shared.connector(&worktree.connection)?;
    let id = logged(
        &shared,
        &forge,
        &worktree.connection,
        "push",
        serde_json::json!({ "branch": branch }),
        None,
    )
    .await?;
    // The commit pushed, by its id: a commit made while it is pushed is not marked pushed.
    let outcome = match repo::head(git, &worktree.path).await {
        Ok(commit) => repo::push(
            git,
            &worktree.path,
            &commit,
            &forge.url,
            &branch,
            forge.credentials.as_ref(),
        )
        .await
        .map(|()| commit),
        Err(error) => Err(error),
    };
    finished(&shared, id, outcome.as_ref().err().map(ToString::to_string), None).await?;
    let commit = outcome?;
    // What was pushed is saved: deleting the session does not warn about it.
    let pushed_ref = snapshot::pushed_ref(key);
    if let Err(error) = git
        .output(process::Run::new(
            &worktree.path,
            ["update-ref", "--", pushed_ref.as_str(), commit.as_str()],
        ))
        .await
    {
        tracing::warn!(%key, "cannot mark what was pushed: {error}");
    }
    let mut pushed = Pushed {
        branch: branch.clone(),
        change: None,
        url: None,
    };
    let Some(OpenChange { title, body, base }) = options.open_change else {
        return Ok(pushed);
    };
    let request = ChangeRequest {
        head: branch,
        base,
        title,
        body,
    };
    let opening = logged(
        &shared,
        &forge,
        &worktree.connection,
        "open_change",
        serde_json::json!({ "head": request.head, "base": request.base, "title": request.title, "body": request.body }),
        Some(id),
    )
    .await?;
    let outcome = connector.open_change(&worktree.repository, &request).await;
    let error = outcome.as_ref().err().map(ToString::to_string);
    let link = outcome.as_ref().ok().map(|item| item.url.clone());
    finished(&shared, opening, error, link).await?;
    let item = outcome?;
    // The user asked for it from this session: theirs, linked.
    let (linked, now) = (item.key.clone(), Timestamp::now());
    shared
        .write(move |w| w.set_link(key, &linked, LinkState::Linked, LinkFound::Opened, now))
        .await?;
    pushed.change = Some(item.key);
    pushed.url = Some(item.url);
    Ok(pushed)
}

/// Logs a write about `forge`'s repository, before it is sent: its id.
async fn logged(
    shared: &Shared,
    forge: &Forge,
    connection: &str,
    action: &'static str,
    payload: serde_json::Value,
    parent: Option<i64>,
) -> Result<i64> {
    let (about, connection) = (forge.logged_as.clone(), connection.to_owned());
    let origin = if parent.is_some() {
        Origin::FollowUp
    } else {
        Origin::Click
    };
    shared
        .write(move |w| {
            w.start_write_about(
                &about,
                &connection,
                action,
                Some(&payload),
                origin,
                parent,
                Timestamp::now(),
            )
        })
        .await
}

/// Logs how write `id` ended.
async fn finished(shared: &Shared, id: i64, error: Option<String>, link: Option<String>) -> Result<()> {
    shared
        .write(move |w| w.finish_write(id, error.as_deref(), link.as_deref()))
        .await
}

/// Clones `repository` of `connection` under the root (`clones/<connection>/<repository>`) with
/// the connection's read token, unless it is there already: its path.
async fn clone_repository(shared: &Shared, connection: &str, repository: &str) -> Result<PathBuf> {
    let path = clone_path(shared, connection, repository)?;
    crate::ready(shared).await?;
    let forge = forge(shared, connection, repository, TokenUse::Read)?;
    let _cloning = shared.git.cloning.lock().await;
    if !path.join(".git").exists() {
        repo::clone(&shared.git.git, &forge.url, &path, forge.credentials.as_ref()).await?;
    }
    Ok(path)
}

/// Clones `repository` of `connection` where [`clones::destination`] says, unless that very
/// clone is there ([`Engine::clone_for_session`]).
async fn clone_for_session(shared: &Arc<Shared>, connection: &str, repository: &str) -> Result<PathBuf> {
    crate::ready(shared).await?;
    let path = clones::destination(shared, connection, repository)?;
    let root = shared
        .git
        .clones
        .first_root()
        .map_or_else(|| shared.git.root.clone(), Path::to_path_buf);
    let forge = forge(shared, connection, repository, TokenUse::Read)?;
    {
        let _cloning = shared.git.cloning.lock().await;
        if !clones::may_clone_into(shared, &root, &path, connection, repository).await? {
            let partial = partial_path(&path);
            // One left by a clone cut short (the app quit) goes first.
            let _ = tokio::fs::remove_dir_all(&partial).await;
            let cloned = repo::clone(&shared.git.git, &forge.url, &partial, forge.credentials.as_ref()).await;
            let placed = match cloned {
                Ok(()) => tokio::fs::rename(&partial, &path)
                    .await
                    .map_err(|error| Error::Git(format!("cannot move the clone to {}: {error}", path.display()))),
                Err(error) => Err(error),
            };
            if let Err(error) = placed {
                let _ = tokio::fs::remove_dir_all(&partial).await;
                remove_empty_parents(&path, &root).await;
                return Err(error);
            }
        }
    }
    clones::local(shared, true).await;
    Ok(path)
}

/// Where a clone for a session is made before it is whole: beside `path`, hidden (never looked
/// at for clones), named for it.
fn partial_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.cloning"))
}

/// A clone for a session given up: what it made removed, the folders made for it too once
/// empty.
async fn discard_partial(shared: &Shared, connection: &str, repository: &str) {
    let Ok(path) = clones::destination(shared, connection, repository) else {
        return;
    };
    // As a clone does: one waiting to clone there clears it first, then clones under the lock.
    let _cloning = shared.git.cloning.lock().await;
    let partial = partial_path(&path);
    if let Err(error) = tokio::fs::remove_dir_all(&partial).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %partial.display(), "cannot remove a clone given up: {error}");
    }
    let root = shared
        .git
        .clones
        .first_root()
        .map_or_else(|| shared.git.root.clone(), Path::to_path_buf);
    remove_empty_parents(&path, &root).await;
}

/// Removes the folders above `path` up to `root` (left) that are empty: made for a clone that
/// did not come.
async fn remove_empty_parents(path: &Path, root: &Path) {
    for folder in path.ancestors().skip(1) {
        if folder == root || !folder.starts_with(root) || tokio::fs::remove_dir(folder).await.is_err() {
            break;
        }
    }
}

/// How long a connection's cached list of repositories is used before it is read again.
pub const REPOSITORIES_FRESH: std::time::Duration = std::time::Duration::from_hours(12);

/// Where Gargouille clones `repository` of `connection`: `clones/<connection>/<repository>` under
/// the root. [`Error::NotConnected`] for a connection id, [`Error::Config`] for a path, that would
/// leave it.
fn clone_path(shared: &Shared, connection: &str, repository: &str) -> Result<PathBuf> {
    if !valid_repository(connection) || connection.contains('/') {
        return Err(Error::NotConnected(connection.to_owned()));
    }
    if !valid_repository(repository) {
        return Err(Error::Config(format!("{repository:?} is not a repository path")));
    }
    Ok(repository_under(
        &shared.git.root.join("clones").join(connection),
        repository,
    ))
}

/// `repository` (`acme/widget`, a forge's path: `/` between its parts) under `base`, a part per
/// component: on Windows a path's separator is `\`, and `acme/widget` joined whole would mix both.
pub(crate) fn repository_under(base: &std::path::Path, repository: &str) -> PathBuf {
    repository
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(base.to_owned(), |path, part| path.join(part))
}

/// What `connection` lists, from the cache when fresh (and `refresh` not asked), else read from
/// its source and cached. A source that lists none lists an empty list. Read again and failing,
/// a cached list is used all the same, unless the user asked.
async fn repositories(shared: &Shared, connection: String, refresh: bool) -> Result<RepositoryList> {
    if !reaches_with_git(shared, &connection) {
        return Err(Error::Config(format!(
            "Gargouille's git does not reach {connection:?}'s repositories"
        )));
    }
    let key = connection.clone();
    let cached = shared.store(move |store| store.read(|r| r.repositories(&key))).await?;
    let now = Timestamp::now();
    let fresh_for = i64::try_from(REPOSITORIES_FRESH.as_millis()).unwrap_or(i64::MAX);
    if let Some(cached) = &cached
        && !refresh
        && now.0.saturating_sub(cached.read_at.0) < fresh_for
    {
        return Ok(cached.clone());
    }
    crate::ready(shared).await?;
    let listed = match shared.connector(&connection)?.repositories().await {
        Ok(listed) => listed,
        Err(gargouille_source::Error::Unsupported) => Vec::new(),
        Err(error) => {
            return match cached {
                Some(cached) if !refresh => {
                    tracing::warn!(connection, "cannot list the repositories again: {error}");
                    Ok(cached)
                }
                _ => Err(error.into()),
            };
        }
    };
    let repositories: Vec<ListedRepository> = listed
        .into_iter()
        .filter(|repository| valid_repository(&repository.path))
        .map(|repository| ListedRepository {
            path: repository.path,
            default_branch: repository.default_branch,
        })
        .collect();
    let stored = repositories.clone();
    shared
        .write(move |w| w.set_repositories(&connection, &stored, now))
        .await?;
    Ok(RepositoryList {
        repositories,
        read_at: now,
    })
}

/// Whether Gargouille's git reaches the repositories of `connection`.
fn reaches_with_git(shared: &Shared, connection: &str) -> bool {
    shared
        .sources
        .connections
        .iter()
        .find(|config| config.id == connection)
        .is_some_and(|config| {
            shared
                .kinds
                .iter()
                .find(|kind| kind.id() == config.kind)
                .is_some_and(|kind| kind.git_access(config).is_some())
        })
}

impl Engine {
    /// The repositories `connection` lists (those the user works on), for the clone picker:
    /// cached, read again from the source once older than [`REPOSITORIES_FRESH`] or when
    /// `refresh` asks. [`Error::Config`] for a connection Gargouille's git does not reach.
    pub fn repositories(&self, connection: String, refresh: bool) -> Handle<RepositoryList> {
        self.spawn(move |shared| Box::pin(async move { repositories(&shared, connection, refresh).await }))
    }

    /// The git clones on this machine, for a new session to work in: the user's, found under
    /// [`GitOptions::clone_roots`] ([`CLONE_DEPTH`](clones::CLONE_DEPTH) deep at most, hidden
    /// folders and links left out), by path, then Gargouille's own; each with the repositories
    /// its remotes are among the connections'. Kept in memory: looked for again when `refresh`
    /// asks, and in the background once older than [`CLONES_FRESH`](clones::CLONES_FRESH) (the
    /// list kept answering meanwhile; a new one published as a
    /// [`Changed::LocalClones`](crate::Changed::LocalClones)).
    pub fn local_clones(&self, refresh: bool) -> Handle<Vec<LocalClone>> {
        self.spawn(move |shared| Box::pin(async move { Ok(clones::local(&shared, refresh).await) }))
    }

    /// What a repository picker lists: the clones on this machine ([`Engine::local_clones`]),
    /// then the repositories the connections list ([`Engine::repositories`]) that no clone is a
    /// remote of; both read again when `refresh` asks. A connection whose repositories cannot be
    /// listed (not connected, say) lists none.
    pub fn repository_choices(&self, refresh: bool) -> Handle<Vec<RepositoryChoice>> {
        self.spawn(move |shared| Box::pin(async move { clones::choices(&shared, refresh).await }))
    }

    /// Where Gargouille's clone of `repository` of `connection` is, when it was cloned
    /// ([`Engine::clone_repository`]); `None` before.
    pub fn cloned(&self, connection: String, repository: String) -> Handle<Option<PathBuf>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let path = clone_path(&shared, &connection, &repository)?;
                let there = tokio::fs::try_exists(path.join(".git")).await.unwrap_or(false);
                Ok(there.then_some(path))
            })
        })
    }

    /// Clones `repository` (`acme/widget`) of `connection` into Gargouille's own clones, with
    /// the connection's read token (never written anywhere), unless it is there already: its
    /// path, to start a session in ([`WorktreeRequest`]).
    pub fn clone_repository(&self, connection: String, repository: String) -> Handle<PathBuf> {
        self.spawn(move |shared| Box::pin(async move { clone_repository(&shared, &connection, &repository).await }))
    }

    /// Where [`Engine::clone_for_session`] would clone `repository` of `connection`, listed by
    /// the connection or not (an item's repository): under the first clone root there is, by its
    /// forge's host.
    pub fn clone_destination(&self, connection: String, repository: String) -> Handle<PathBuf> {
        self.spawn(move |shared| Box::pin(async move { clones::destination(&shared, &connection, &repository) }))
    }

    /// Clones `repository` of `connection` for a new session to work in, where the picker said
    /// ([`RepositoryChoice::NotCloned`]'s `destination`: under the first clone root there is, by
    /// its forge's host), with the connection's read token (never written anywhere): its path.
    /// A clone of that very repository already there is used. Never inside another clone, nor
    /// over a folder that is something else: refused, said why. It is cloned beside its place
    /// first and moved there once whole, so a clone cut short is never taken for one. Given up
    /// (the handle dropped), git is stopped and what it made removed. The clones found are read
    /// again, the new one among them ([`Engine::local_clones`]).
    ///
    /// [`RepositoryChoice::NotCloned`]: gargouille_model::agent::RepositoryChoice::NotCloned
    pub fn clone_for_session(&self, connection: String, repository: String) -> Handle<PathBuf> {
        let (answer, handle) = Handle::pair();
        let shared = Arc::clone(&self.shared);
        self.runtime().spawn(async move {
            let cloning = clone_for_session(&shared, &connection, &repository);
            let given_up = async {
                while !answer.given_up() {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            };
            // Given up: git is killed with the clone's future, its folder removed below.
            let cloned = tokio::select! {
                cloned = cloning => Some(cloned),
                () = given_up => None,
            };
            match cloned {
                Some(cloned) => answer.send(cloned),
                None => discard_partial(&shared, &connection, &repository).await,
            }
        });
        handle
    }

    /// Whether Gargouille's git reaches the repositories of `connection` (its kind says how): a
    /// session about one of its items can work in a worktree. Whether it connected is not said.
    #[must_use]
    pub fn reaches_with_git(&self, connection: &str) -> bool {
        reaches_with_git(&self.shared, connection)
    }

    /// The default branch of the repository `session` works on, as the source has it (`main`),
    /// asked with the connection's read token. [`Error::NoWorktree`] for a session not working in
    /// git.
    pub fn default_branch(&self, session: SessionKey) -> Handle<String> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let worktree = required(&shared, session).await?;
                crate::ready(&shared).await?;
                let forge = forge(&shared, &worktree.connection, &worktree.repository, TokenUse::Read)?;
                let branch =
                    repo::default_branch(&shared.git.git, &worktree.path, &forge.url, forge.credentials.as_ref())
                        .await?;
                Ok(branch.strip_prefix("refs/heads/").unwrap_or(&branch).to_owned())
            })
        })
    }

    /// What deleting `session` would lose of the worktree Gargouille created for it, to warn
    /// first: changes not committed, untracked files (ignored ones not), commits since it
    /// started that were never pushed (to a branch the clone tracks, or by Gargouille). `None`
    /// when nothing would be: no worktree, the clone itself (it stays), or all saved.
    pub fn unsaved_work(&self, session: SessionKey) -> Handle<Option<UnsavedWork>> {
        self.spawn(move |shared| Box::pin(async move { unsaved_work(&shared, session).await }))
    }

    /// Where `session` works in git; `None` when it was started without a worktree.
    pub fn worktree(&self, session: SessionKey) -> Handle<Option<Worktree>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.session_worktree(session)))
                    .await
            })
        })
    }

    /// `session`'s snapshots, one per turn that changed its worktree (and per batch of background
    /// work that ended while it was idle, ACP v2), in order; once the last turn's end is done.
    /// Each new one is published as a [`Changed::Snapshot`](crate::Changed::Snapshot) before it
    /// can be read. [`Error::NoWorktree`] for a session not working in git.
    pub fn snapshots(&self, session: SessionKey) -> Handle<Vec<Snapshot>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.git.lock(session);
                let _held = lock.lock().await;
                let worktree = required(&shared, session).await?;
                snapshot::list(&shared.git.git, &worktree.path, session).await
            })
        })
    }

    /// Snapshots `session`'s worktree now, as at the end of a turn (published the same way):
    /// `None` when nothing changed since the last snapshot.
    pub fn snapshot(&self, session: SessionKey) -> Handle<Option<Snapshot>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.git.lock(session);
                let _held = lock.lock().await;
                let worktree = required(&shared, session).await?;
                snapshot_locked(&shared, session, &worktree).await
            })
        })
    }

    /// The changes of `session`'s worktree from `from` to `to`, as a patch (32 MiB at most):
    /// between two snapshots, since the last one ([`SnapshotPoint::Now`]), from where the session
    /// started ([`SnapshotPoint::Base`]: its worktree's `HEAD` then, commits made since included).
    pub fn snapshot_diff(&self, session: SessionKey, from: SnapshotPoint, to: SnapshotPoint) -> Handle<String> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.git.lock(session);
                let _held = lock.lock().await;
                let worktree = required(&shared, session).await?;
                snapshot::diff(&shared.git.git, &worktree.path, session, from, to).await
            })
        })
    }

    /// On the user's click: pushes `session`'s worktree (its `HEAD`) to `options.branch` at the
    /// source, with the connection's write token in git's environment only (never forced, no
    /// hook run), then opens a pull or merge request from it when asked, through the source.
    /// Both are logged like every write; the one opened is linked to the session.
    pub fn push(&self, session: SessionKey, options: PushOptions) -> Handle<Pushed> {
        self.spawn(move |shared| Box::pin(push(shared, session, options)))
    }

    /// The pull and merge requests linked to `session`, offered for linking at the end of its
    /// turns (named in its tool calls, or items of any kind in its agent's last message), or
    /// dismissed; once the last turn's end is done, but for the items still being read from their
    /// source. A new
    /// offer is published as a [`Changed::Session`](crate::Changed::Session).
    pub fn session_links(&self, session: SessionKey) -> Handle<Vec<SessionLink>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let lock = shared.git.lock(session);
                let _held = lock.lock().await;
                shared
                    .store(move |store| store.read(|r| r.session_links(session)))
                    .await
            })
        })
    }

    /// The user links `item` to `session` (one offered, or any).
    pub fn link_item(&self, session: SessionKey, item: ItemKey) -> Handle<()> {
        self.set_links(session, vec![item], LinkState::Linked)
    }

    /// The user dismisses `item` for `session`: it is not offered again.
    pub fn dismiss_link(&self, session: SessionKey, item: ItemKey) -> Handle<()> {
        self.set_links(session, vec![item], LinkState::Dismissed)
    }

    /// The user links `items` to `session` at once (what its turns offered: Link all), in one
    /// write.
    pub fn link_items(&self, session: SessionKey, items: Vec<ItemKey>) -> Handle<()> {
        self.set_links(session, items, LinkState::Linked)
    }

    /// The user dismisses `items` for `session` at once (Dismiss all), in one write: none is
    /// offered again.
    pub fn dismiss_links(&self, session: SessionKey, items: Vec<ItemKey>) -> Handle<()> {
        self.set_links(session, items, LinkState::Dismissed)
    }

    fn set_links(&self, session: SessionKey, items: Vec<ItemKey>, state: LinkState) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let now = Timestamp::now();
                // Nothing to set: nothing written.
                if items.is_empty() {
                    return Ok(());
                }
                let stored = shared
                    .write(move |w| {
                        for item in &items {
                            // No such session: none of them is.
                            if !w.set_link(session, item, state, LinkFound::User, now)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    })
                    .await?;
                if stored {
                    Ok(())
                } else {
                    Err(Error::UnknownSession(session))
                }
            })
        })
    }
}
