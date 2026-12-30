//! The git clones already on this machine, for a new session to work in: the user's, found under
//! the folders where they keep them ([`GitOptions::clone_roots`](super::GitOptions::clone_roots),
//! [`CLONE_DEPTH`] deep at most), and Gargouille's own (`clones/<connection>/<repository>` under
//! its root). Each is matched by its remotes to the repositories the connections reach.
//!
//! The list is read once and kept in memory: answered from there, read again when asked, and in
//! the background once older than [`CLONES_FRESH`] (published as a [`Changed::LocalClones`] when
//! it changed). A picker lists them first, then the repositories the connections list that no
//! clone is a remote of ([`choices`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gargouille_model::agent::{LocalClone, RepositoryChoice, SourceRepository};

use super::process::{Git, Run, Runs as _};
use crate::{Changed, Result, Shared};

/// The folders of the home directory where the user's clones are looked for unless
/// `settings.toml` says: `~/github`, `~/src`, `~/code`…
pub const CLONE_FOLDERS: &[&str] = &[
    "github",
    "gitlab",
    "src",
    "code",
    "projects",
    "repos",
    "git",
    "dev",
    "workspace",
];

/// How deep under a root a clone is looked for: `~/src/github.com/acme/widget` is 3.
pub const CLONE_DEPTH: usize = 3;

/// How long the clones found are used before they are looked for again, in the background.
pub const CLONES_FRESH: Duration = Duration::from_mins(5);

/// How long looking for the clones may take: a root that does not answer in time (a mount gone
/// stale) or a git that hangs costs what was not read by then, not the list.
pub const CLONES_READ_LIMIT: Duration = Duration::from_secs(20);

/// Where the user's clones are looked for under `home` unless `settings.toml` says: its
/// [`CLONE_FOLDERS`].
#[must_use]
pub fn default_clone_roots(home: &Path) -> Vec<PathBuf> {
    CLONE_FOLDERS.iter().map(|folder| home.join(folder)).collect()
}

/// The clones found, kept in memory.
#[derive(Debug)]
pub(crate) struct Clones {
    /// Where the user's are looked for, absolute.
    roots: Vec<PathBuf>,
    /// The last list read.
    cached: Mutex<Option<Kept>>,
    /// One read at a time.
    reading: tokio::sync::Mutex<()>,
    /// A read runs in the background.
    refreshing: AtomicBool,
    /// How long a read may take ([`CLONES_READ_LIMIT`]).
    limit: Mutex<Duration>,
}

/// A list read.
#[derive(Debug, Clone)]
struct Kept {
    /// When.
    at: Instant,
    /// What its clones were matched to: a list for other connections is none.
    reach: Reach,
    list: Arc<Vec<LocalClone>>,
}

/// The connections the clones are matched to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reach {
    /// All of them, by id: Gargouille's own clones are in a folder of each.
    connections: Vec<String>,
    /// Those its git reaches, with where their repositories are: `(id, base URL)`.
    reached: Vec<(String, String)>,
}

impl Clones {
    pub(crate) fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots: roots
                .into_iter()
                .map(|root| std::path::absolute(&root).unwrap_or(root))
                .collect(),
            cached: Mutex::default(),
            reading: tokio::sync::Mutex::const_new(()),
            refreshing: AtomicBool::new(false),
            limit: Mutex::new(CLONES_READ_LIMIT),
        }
    }

    fn limit(&self) -> Duration {
        *self.limit.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A read may take `limit` (the unix tests: a git that never answers is a shell script).
    #[cfg(all(test, unix))]
    pub(crate) fn set_limit(&self, limit: Duration) {
        *self.limit.lock().unwrap_or_else(PoisonError::into_inner) = limit;
    }

    /// The list kept, when it is for the connections `reach`.
    fn cached(&self, reach: &Reach) -> Option<Kept> {
        let cached = self.cached.lock().unwrap_or_else(PoisonError::into_inner);
        cached.as_ref().filter(|kept| kept.reach == *reach).cloned()
    }

    /// Keeps `list`, read for `reach`: whether it differs from the one kept.
    fn keep(&self, reach: Reach, list: Arc<Vec<LocalClone>>) -> bool {
        let mut cached = self.cached.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = cached.as_ref().is_none_or(|kept| *kept.list != *list);
        *cached = Some(Kept {
            at: Instant::now(),
            reach,
            list,
        });
        changed
    }

    /// The list kept is stale (tests).
    #[cfg(test)]
    pub(crate) fn age(&self) {
        if let Some(kept) = self.cached.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            kept.at = Instant::now()
                .checked_sub(CLONES_FRESH + Duration::from_secs(1))
                .unwrap_or(kept.at);
        }
    }
}

/// The clones on this machine: the user's (by path), then Gargouille's own (by path). From
/// memory unless `refresh` asks or none was read yet for the connections as they are now; stale, read again in the background.
pub(crate) async fn local(shared: &Arc<Shared>, refresh: bool) -> Vec<LocalClone> {
    let clones = &shared.git.clones;
    if !refresh && let Some(Kept { at, list, .. }) = clones.cached(&reach(shared)) {
        if at.elapsed() >= CLONES_FRESH && !clones.refreshing.swap(true, Ordering::SeqCst) {
            let shared = Arc::clone(shared);
            tokio::spawn(async move {
                // Done, or the task gone (a panic): the next stale read refreshes again.
                let _refreshed = Refreshed(Arc::clone(&shared));
                let _reading = shared.git.clones.reading.lock().await;
                read_again(&shared).await;
            });
        }
        return list.as_ref().clone();
    }
    let _reading = clones.reading.lock().await;
    // Read meanwhile by another call.
    if !refresh && let Some(Kept { list, .. }) = clones.cached(&reach(shared)) {
        return list.as_ref().clone();
    }
    read_again(shared).await.as_ref().clone()
}

/// A background read ends, whatever ends it.
struct Refreshed(Arc<Shared>);

impl Drop for Refreshed {
    fn drop(&mut self) {
        self.0.git.clones.refreshing.store(false, Ordering::SeqCst);
    }
}

/// Looks for the clones again and keeps them: published when they changed. Its caller holds
/// the reading lock.
async fn read_again(shared: &Arc<Shared>) -> Arc<Vec<LocalClone>> {
    let reach = reach(shared);
    let list = Arc::new(read(shared, &reach).await);
    if shared.git.clones.keep(reach, Arc::clone(&list)) {
        shared.publish_unrecorded(Changed::LocalClones, String::new()).await;
    }
    list
}

impl Clones {
    /// The first root that is there: where a repository picked for a session is cloned.
    pub(crate) fn first_root(&self) -> Option<&Path> {
        self.roots.iter().map(PathBuf::as_path).find(|root| root.is_dir())
    }
}

/// Where `repository` of `connection` (its repositories at `base_url`) is cloned for a session:
/// under `root` (the first clone root there is) by its forge's host (the connection's id for a
/// forge with no host: a `file` URL) then its path there, `~/src/github.com/acme/widget`, so two
/// forges' `acme/widget` never meet; without a root, with Gargouille's own clones.
pub(crate) fn destination_under(
    shared: &Shared,
    root: Option<&Path>,
    connection: &str,
    base_url: &str,
    repository: &str,
) -> Result<PathBuf> {
    let own = super::clone_path(shared, connection, repository)?;
    let Some(root) = root else { return Ok(own) };
    let host = base_url
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .and_then(|host| host.rsplit('@').next())
        .filter(|host| !host.is_empty() && super::valid_repository(host))
        .unwrap_or(connection);
    Ok(super::repository_under(&root.join(host), repository))
}

/// Where `repository` of `connection` is cloned for a session ([`destination_under`]): the first
/// clone root there is now.
pub(crate) fn destination(shared: &Shared, connection: &str, repository: &str) -> Result<PathBuf> {
    let base_url = reach(shared)
        .reached
        .into_iter()
        .find(|(id, _)| id == connection)
        .map(|(_, base_url)| base_url)
        .ok_or_else(|| crate::Error::NotConnected(connection.to_owned()))?;
    destination_under(
        shared,
        shared.git.clones.first_root(),
        connection,
        &base_url,
        repository,
    )
}

/// Whether `path` may take a clone of `repository` of `connection` for a session: `Ok(true)` when
/// a clone of that very repository is already there (to use), `Ok(false)` when nothing is (to
/// clone into); refused when a folder up to `root` is a clone (it would go inside it), or when
/// something else is there.
pub(crate) async fn may_clone_into(
    shared: &Shared,
    root: &Path,
    path: &Path,
    connection: &str,
    repository: &str,
) -> Result<bool> {
    for folder in path.ancestors().skip(1) {
        if std::fs::symlink_metadata(folder.join(".git")).is_ok() {
            return Err(crate::Error::Config(format!(
                "{} is a clone: {repository} is not cloned inside it",
                folder.display()
            )));
        }
        if folder == root {
            break;
        }
    }
    if std::fs::symlink_metadata(path).is_err() {
        return Ok(false);
    }
    let ours = std::fs::symlink_metadata(path.join(".git")).is_ok()
        && remotes(&shared.git.git, path).await.is_ok_and(|remotes| {
            matched(&reach(shared).reached, &remotes)
                .iter()
                .any(|found| found.connection == connection && found.repository.eq_ignore_ascii_case(repository))
        });
    if ours {
        Ok(true)
    } else {
        Err(crate::Error::Config(format!(
            "{} is there already, and it is not a clone of {repository}",
            path.display()
        )))
    }
}

/// Looks for the clones, within the read's time limit: under the roots, then under Gargouille's
/// own root. A root not read in time is left out, said so; a clone whose remotes are not read in
/// time is listed matched to nothing.
async fn read(shared: &Shared, reach: &Reach) -> Vec<LocalClone> {
    let deadline = tokio::time::Instant::now() + shared.git.clones.limit();
    let own_root = shared.git.root.join("clones");
    let walked = |root: PathBuf, depth: Option<usize>| async move {
        let walking = tokio::task::spawn_blocking({
            let root = root.clone();
            move || walk(&root, depth)
        });
        match tokio::time::timeout_at(deadline, walking).await {
            Ok(Ok(found)) => found,
            Ok(Err(error)) => {
                tracing::warn!(root = %root.display(), "cannot look for clones there: {error}");
                Vec::new()
            }
            // Its thread ends on its own.
            Err(_) => {
                tracing::warn!(root = %root.display(), "looking for clones there took too long: left out");
                Vec::new()
            }
        }
    };
    let roots = shared.git.clones.roots.clone();
    let mut mine: Vec<PathBuf> =
        futures::future::join_all(roots.into_iter().map(|root| walked(root, Some(CLONE_DEPTH))))
            .await
            .into_iter()
            .flatten()
            .collect();
    mine.sort();
    mine.dedup();
    let mut own = Vec::new();
    for connection in &reach.connections {
        let under = own_root.join(connection);
        for path in walked(under.clone(), None).await {
            let repository = path.strip_prefix(&under).ok().and_then(|relative| {
                let parts: Vec<String> = relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect();
                Some(parts.join("/")).filter(|repository| super::valid_repository(repository))
            });
            if let Some(repository) = repository {
                own.push((path, connection.clone(), repository));
            }
        }
    }
    own.sort();
    let git = &shared.git.git;
    let mut clones: Vec<LocalClone> = futures::stream::iter(mine)
        .map(|path| {
            let reached = &reach.reached;
            async move {
                // A git past the deadline is killed with its future.
                let repositories = match tokio::time::timeout_at(deadline, remotes(git, &path)).await {
                    Ok(Ok(remotes)) => matched(reached, &remotes),
                    Ok(Err(error)) => {
                        tracing::debug!(path = %path.display(), "cannot read the clone's remotes: {error}");
                        Vec::new()
                    }
                    Err(_) => {
                        tracing::warn!(path = %path.display(), "reading the clone's remotes took too long");
                        Vec::new()
                    }
                };
                LocalClone {
                    path,
                    repositories,
                    gargouille: false,
                }
            }
        })
        .buffered(8)
        .collect()
        .await;
    clones.extend(own.into_iter().map(|(path, connection, repository)| LocalClone {
        path,
        repositories: vec![SourceRepository { connection, repository }],
        gargouille: true,
    }));
    clones
}

/// The connections as they are now.
fn reach(shared: &Shared) -> Reach {
    let now = shared.connections.now();
    let configured = &now.config.connections;
    Reach {
        connections: configured.iter().map(|config| config.id.clone()).collect(),
        reached: configured
            .iter()
            .filter_map(|config| Some((config.id.clone(), now.kind_of(config)?.git_access(config)?.base_url)))
            .collect(),
    }
}

/// The repositories `remotes` (URLs, in order) are among those of `reached`, each once.
fn matched(reached: &[(String, String)], remotes: &[String]) -> Vec<SourceRepository> {
    let mut repositories = Vec::new();
    for url in remotes {
        for (connection, base_url) in reached {
            if let Some(repository) = repository_at(base_url, url) {
                let found = SourceRepository {
                    connection: connection.clone(),
                    repository,
                };
                if !repositories.contains(&found) {
                    repositories.push(found);
                }
            }
        }
    }
    repositories
}

/// The folders under `root` holding a clone (a `.git` folder or file), `depth` levels deep at most (any
/// depth: `None`); hidden folders, links and what is inside a clone left out. `root` itself
/// counts.
fn walk(root: &Path, depth: Option<usize>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![(root.to_path_buf(), 0)];
    while let Some((folder, level)) = folders.pop() {
        // A clone's `.git` is a folder, a linked worktree's (or a separate git dir's) a file.
        if std::fs::symlink_metadata(folder.join(".git")).is_ok() {
            found.push(folder);
            continue;
        }
        if depth.is_some_and(|depth| level >= depth) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            // A link is not followed: no loop, no clone found twice.
            if !hidden && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push((entry.path(), level + 1));
            }
        }
    }
    found
}

/// The fetch URLs of the clone at `dir`'s remotes: `origin`'s first, the others by name.
async fn remotes(git: &Git, dir: &Path) -> Result<Vec<String>> {
    let listed = git.output(Run::new(dir, ["remote", "-v"])).await?;
    let mut remotes: Vec<(String, String)> = listed
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once('\t')?;
            let url = rest.strip_suffix(" (fetch)")?;
            Some((name.to_owned(), url.to_owned()))
        })
        .collect();
    remotes.sort_by(|(a, _), (b, _)| (a != "origin", a).cmp(&(b != "origin", b)));
    Ok(remotes.into_iter().map(|(_, url)| url).collect())
}

/// The repository (`acme/widget`) a remote's `url` is under `base_url` (where a connection's
/// repositories are: `https://github.com/`), whatever the URL's form: `https`, `ssh`, scp-like
/// (`git@github.com:acme/widget.git`), `file`; with or without `.git`, a user or a port, the host
/// in any case. `None` when it is not one of its repositories.
pub(crate) fn repository_at(base_url: &str, url: &str) -> Option<String> {
    let base = location(base_url)?;
    let at = location(url)?;
    // Over http, a port is a server of its own; ssh has its own port, whatever the base's.
    if at.host != base.host || at.port.zip(base.port).is_some_and(|(at, base)| at != base) {
        return None;
    }
    let prefix = match base.path.trim_end_matches('/') {
        "" => String::new(),
        path => format!("{path}/"),
    };
    let rest = at.path.strip_prefix(&prefix)?.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    super::valid_repository(rest).then(|| rest.to_owned())
}

/// Where a git URL points.
#[derive(Debug, PartialEq, Eq)]
struct Location {
    /// In lower case, without a user; empty for a `file` URL.
    host: String,
    /// Over http(s): its port, said or the scheme's own; `None` over any other way.
    port: Option<u16>,
    /// As given, without a leading `/`.
    path: String,
}

/// Where the git URL `url` points: `https`, `ssh`, scp-like, `file`.
fn location(url: &str) -> Option<Location> {
    let url = url.trim();
    let (scheme, authority, path) = match url.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("file") => {
            return Some(Location {
                host: String::new(),
                port: None,
                path: rest.trim_start_matches('/').to_owned(),
            });
        }
        Some((scheme, rest)) => {
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            (scheme.to_ascii_lowercase(), authority, path)
        }
        // scp-like: `[user@]host:path`, no slash before the colon.
        None => {
            let (authority, path) = url.split_once(':')?;
            if authority.contains(['/', '\\']) {
                return None;
            }
            ("ssh".to_owned(), authority, path)
        }
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => (name, port.parse().ok()),
        _ => (host, None),
    };
    if host.is_empty() {
        return None;
    }
    let port = match scheme.as_str() {
        "https" => Some(port.unwrap_or(443)),
        "http" => Some(port.unwrap_or(80)),
        _ => None,
    };
    Some(Location {
        host: host.to_ascii_lowercase(),
        port,
        path: path.trim_start_matches('/').to_owned(),
    })
}

/// What a picker lists: the clones ([`local`]), then the repositories the connections list
/// ([`super::repositories`], read again when `refresh` asks) that no clone is a remote of, each
/// once. A connection whose repositories cannot be listed lists none.
pub(crate) async fn choices(shared: &Arc<Shared>, refresh: bool) -> Result<Vec<RepositoryChoice>> {
    let clones = local(shared, refresh).await;
    let mut seen: HashSet<(String, String)> = clones
        .iter()
        .flat_map(|clone| &clone.repositories)
        .map(|found| (found.connection.clone(), found.repository.to_lowercase()))
        .collect();
    let mut choices: Vec<RepositoryChoice> = clones.into_iter().map(RepositoryChoice::Cloned).collect();
    let root = shared.git.clones.first_root().map(Path::to_path_buf);
    for (connection, base_url) in reach(shared).reached {
        let listed = match super::repositories(shared, connection.clone(), refresh).await {
            Ok(listed) => listed,
            Err(error) => {
                tracing::debug!(connection, "its repositories are not listed: {error}");
                continue;
            }
        };
        for repository in listed.repositories {
            if seen.insert((connection.clone(), repository.path.to_lowercase()))
                && let Ok(destination) =
                    destination_under(shared, root.as_deref(), &connection, &base_url, &repository.path)
            {
                choices.push(RepositoryChoice::NotCloned {
                    connection: connection.clone(),
                    repository,
                    destination,
                });
            }
        }
    }
    Ok(choices)
}
