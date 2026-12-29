//! Gargouille's git: the worktrees sessions work in, made from a clone (at a pull or merge
//! request's head, at the repository's default branch, or the clone itself) and removed when
//! Gargouille made them (never the clone); the clones of this machine; the connections'
//! repositories. When a worktree is made, snapshotted, pushed or removed is its session's
//! [`workspace`](crate::workspace)'s.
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
//! - `clones`: the clones already on this machine, the user's and Gargouille's own, matched to
//!   the connections' repositories, for a new session to work in.

pub(crate) mod clones;
mod process;
pub(crate) mod repo;
pub(crate) mod snapshot;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use gargouille_model::Timestamp;
use gargouille_model::agent::{
    ListedRepository, LocalClone, RepositoryChoice, RepositoryList, Worktree, WorktreeAt, WorktreeRequest,
};
use gargouille_source::{Auth, ConnectionConfig, GitAccess, Secrets as _, SourceKind, TokenUse};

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

/// The engine's git: how it runs, the tokens of the connections it reaches, and the clones.
pub(crate) struct Worktrees {
    pub(crate) git: Git,
    /// Absolute.
    root: PathBuf,
    /// The tokens of the connections whose kind Gargouille's git reaches, read once when
    /// connecting.
    tokens: RwLock<HashMap<String, Arc<Tokens>>>,
    /// One clone at a time.
    cloning: tokio::sync::Mutex<()>,
    /// Names worktrees apart.
    next: AtomicU64,
    /// The clones on this machine, as last found.
    clones: clones::Clones,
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
            cloning: tokio::sync::Mutex::const_new(()),
            next: AtomicU64::new(0),
            clones: clones::Clones::new(options.clone_roots),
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

    fn worktrees(&self) -> PathBuf {
        self.root.join("worktrees")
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

    /// A name no other worktree has.
    fn name(&self) -> String {
        format!("{}-{}", Timestamp::now().0, self.next.fetch_add(1, Ordering::Relaxed))
    }
}

/// A forge's repository, as Gargouille's git reaches it.
pub(crate) struct Forge {
    /// The kind's and the connection's: `github:github.com/acme/widget`, what writes are logged
    /// about.
    pub(crate) logged_as: String,
    /// Its URL.
    pub(crate) url: String,
    access: GitAccess,
    pub(crate) credentials: Option<Credentials>,
}

/// `repository` of `connection`, with its token for `usage`: [`Error::NotConnected`] when the
/// connection did not connect, or when it is authenticated by a token and has none for `usage`
/// (never reached unauthenticated instead). A public connection (`auth = "none"`) has none.
/// Once [`crate::ready`].
pub(crate) fn forge(shared: &Shared, connection: &str, repository: &str, usage: TokenUse) -> Result<Forge> {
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
}
