//! Sessions working in git, through the engine, with the fake agent as a process and a bare
//! repository as the forge (a `file://` URL): a worktree at a pull request's head, at the default
//! branch, or the clone itself; the agent getting no token; snapshots at each turn's end; links
//! found and offered; pushing and opening a pull request on the user's click; the worktree going
//! with its session, never the clone; snapshots when background work ends while idle (ACP v2).
//! No network, no real token, the user's git configuration kept out.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use gargouille_model::agent::{
    Attachment, Entry, FirstMessage, LinkFound, LinkState, ListedRepository, LocalClone, MessageRole, OpenChange,
    PushOptions, RepositoryChoice, SessionDraft, SessionKey, SnapshotPoint, SourceRepository, StartAction,
    StartOptions, StartSteps, StepProgress, Workplace, WorktreeAt, WorktreeRequest,
};
use gargouille_model::{Item, ItemKey, ItemLink, ItemState, ItemType, Timestamp};
use gargouille_source::{
    Account, ChangeRequest, ConnectionConfig, Connector, FeedConfig, FeedKind, FeedState, GitAccess, Poll, PollReport,
    Secrets, SourceKind,
};

use super::{TempDir, changes_from_now, fake_agent, options};
use crate::git::tests::{Scratch, files_holding};
use crate::{AgentsConfig, Changed, Engine, EngineOptions, GitOptions, SourcesConfig, TokenStore};

const TOKEN: &str = "forge-read-token-81c2";
const WRITE_TOKEN: &str = "forge-write-token-93d4";

/// Runs `future` on a runtime of its own.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    futures::executor::block_on(future)
}

/// What the forge's connector was asked, and answers.
#[derive(Default)]
struct Forge {
    base_url: String,
    opened: Mutex<Vec<(String, ChangeRequest)>>,
    /// How many times its repositories were listed.
    listed: std::sync::atomic::AtomicUsize,
}

/// The one pull request its forge gives by its key.
const READABLE: u64 = 21;

struct ForgeKind(Arc<Forge>);
struct ForgeConnector(Arc<Forge>);

impl SourceKind for ForgeKind {
    fn id(&self) -> &'static str {
        "forge"
    }

    fn identity(&self) -> gargouille_model::SourceIdentity {
        gargouille_model::SourceIdentity {
            id: "forge",
            name: "Forge",
            mark: b"<svg/>",
            color_light: 0,
            color_dark: 0,
            reactions: &[],
        }
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        &[]
    }

    fn connect(
        &self,
        _connection: &ConnectionConfig,
        _secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        Ok(Arc::new(ForgeConnector(Arc::clone(&self.0))))
    }

    fn git_access(&self, _connection: &ConnectionConfig) -> Option<GitAccess> {
        Some(GitAccess {
            base_url: self.0.base_url.clone(),
            username: "x-access-token",
            change_refs: "refs/pull",
        })
    }

    /// `https://forge.test/<owner>/<repo>/pull/<n>`.
    fn parse_link(&self, text: &str) -> Option<ItemLink> {
        let url = text.trim();
        let rest = url.strip_prefix("https://forge.test/")?;
        let mut parts = rest.split('/');
        let (owner, repo, kind, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let number = number.parse().ok()?;
        (kind == "pull").then(|| ItemLink {
            key: ItemKey::change("forge", "forge.test", &format!("{owner}/{repo}"), number),
            target: None,
            url: url.to_owned(),
        })
    }
}

fn change(number: u64) -> ItemKey {
    ItemKey::change("forge", "forge.test", "acme/widget", number)
}

fn item(number: u64) -> Item {
    Item {
        key: change(number),
        connection: "forge".into(),
        item_type: ItemType::PullRequest,
        title: format!("Change {number}"),
        state: ItemState::Open,
        url: format!("https://forge.test/acme/widget/pull/{number}"),
        author: None,
        author_is_bot: false,
        created_at: None,
        updated_at: Timestamp(1),
        labels: Vec::new(),
        stack: None,
        ext: None,
        author_avatar: None,
    }
}

impl Connector for ForgeConnector {
    fn account(&self) -> BoxFuture<'_, gargouille_source::Result<Account>> {
        Box::pin(async {
            Ok(Account {
                login: "me".into(),
                cannot_read: Vec::new(),
                scopes: gargouille_source::Scopes::NotListed,
                missing_to_read: Vec::new(),
                missing_to_write: Vec::new(),
            })
        })
    }

    fn poll<'a>(
        &'a self,
        _feed: &'a FeedConfig,
        _state: &'a FeedState,
        _report: &'a dyn PollReport,
    ) -> BoxFuture<'a, gargouille_source::Result<Poll>> {
        Box::pin(async { Err(gargouille_source::Error::Unsupported) })
    }

    /// `acme/widget`, and a path Gargouille's git would refuse (left out).
    fn repositories(&self) -> BoxFuture<'_, gargouille_source::Result<Vec<gargouille_source::Repository>>> {
        Box::pin(async move {
            self.0.listed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(["acme/widget", "acme/../escape", "acme/api"]
                .into_iter()
                .map(|path| gargouille_source::Repository {
                    path: path.to_owned(),
                    clone_url: format!("{}{path}.git", self.0.base_url),
                    default_branch: Some("main".into()),
                })
                .collect())
        })
    }

    fn lookup<'a>(
        &'a self,
        query: &'a gargouille_source::Lookup,
    ) -> BoxFuture<'a, gargouille_source::Result<Vec<Item>>> {
        let known = matches!(query, gargouille_source::Lookup::Reference(key) if *key == change(READABLE));
        Box::pin(async move { Ok(known.then(|| item(READABLE)).into_iter().collect()) })
    }

    fn open_change<'a>(
        &'a self,
        repository: &'a str,
        change: &'a ChangeRequest,
    ) -> BoxFuture<'a, gargouille_source::Result<Item>> {
        Box::pin(async move {
            self.0
                .opened
                .lock()
                .unwrap()
                .push((repository.to_owned(), change.clone()));
            Ok(item(33))
        })
    }
}

struct ForgeTokens;

impl TokenStore for ForgeTokens {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, crate::Result<Option<String>>> {
        Box::pin(async move {
            Ok(match account {
                "forge" => Some(TOKEN.to_owned()),
                "forge:write" => Some(WRITE_TOKEN.to_owned()),
                _ => None,
            })
        })
    }
}

/// A forge, a clone of it, and an engine whose fake agent runs git with the scratch
/// configuration.
struct Setup {
    scratch: Scratch,
    forge: Arc<Forge>,
    clone: PathBuf,
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let scratch = Scratch::new();
        let base_url = scratch.forge();
        let clone = scratch.clone_of(&base_url);
        Self {
            forge: Arc::new(Forge {
                base_url,
                ..Forge::default()
            }),
            scratch,
            clone,
            dir: TempDir::new(),
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.0.join("data")
    }

    fn engine(&self) -> Engine {
        let sources = "version = 1\n\n[[connection]]\nid = \"forge\"\nkind = \"forge\"\nurl = \"https://forge.test\"\n";
        self.engine_with(sources, Arc::new(ForgeTokens), None)
    }

    /// An engine with `sources`, its tokens from `tokens`, git as `program`.
    fn engine_with(&self, sources: &str, tokens: Arc<dyn TokenStore>, program: Option<PathBuf>) -> Engine {
        let path = self.dir.0.join("agents.toml");
        let mut file = crate::AgentsFile::open(&path).unwrap();
        file.set_agent(&crate::NewAgent {
            id: "fake".into(),
            name: "Fake".into(),
            command: fake_agent().display().to_string(),
            args: Vec::new(),
            env: self.scratch.environment(),
        })
        .unwrap();
        file.set_agent(&crate::NewAgent {
            id: "fake-v2".into(),
            name: "Fake v2".into(),
            command: fake_agent().display().to_string(),
            args: vec!["--protocol".into(), "2".into()],
            env: self.scratch.environment(),
        })
        .unwrap();
        file.set_agent(&crate::NewAgent {
            id: "missing".into(),
            name: "Missing".into(),
            command: "gargouille-no-such-agent".into(),
            args: Vec::new(),
            env: Vec::new(),
        })
        .unwrap();
        file.save().unwrap();
        let engine = Engine::start(EngineOptions {
            sources: SourcesConfig::parse(sources).unwrap(),
            agents: AgentsConfig::load(&path).unwrap(),
            kinds: vec![Arc::new(ForgeKind(Arc::clone(&self.forge)))],
            tokens,
            git: GitOptions {
                root: self.root(),
                program,
                environment: self.scratch.environment(),
                clone_roots: vec![self.code(), self.scratch.path("nowhere")],
            },
            ..options(&self.dir)
        })
        .unwrap();
        block_on(engine.ready()).unwrap();
        engine
    }

    fn start(&self, engine: &Engine, agent: &str, at: WorktreeAt) -> crate::Result<SessionKey> {
        block_on(engine.start_session(
            agent.into(),
            Workplace::Worktree {
                clone: self.clone.clone(),
                request: WorktreeRequest {
                    connection: "forge".into(),
                    repository: "acme/widget".into(),
                    at,
                },
            },
            StartOptions::default(),
        ))
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        self.scratch.run(dir, args)
    }

    fn bare(&self) -> PathBuf {
        self.scratch.path("remote/acme/widget.git")
    }

    /// Where the user keeps their clones: a root the engine looks for clones under.
    fn code(&self) -> PathBuf {
        self.scratch.path("code")
    }

    /// A repository of the user's at `path` under [`Setup::code`], with `remotes` (name, URL).
    fn user_repository(&self, path: &str, remotes: &[(&str, &str)]) -> PathBuf {
        let dir = self.code().join(path);
        std::fs::create_dir_all(&dir).unwrap();
        self.git(&dir, &["init", "-q"]);
        for (name, url) in remotes {
            self.git(&dir, &["remote", "add", name, url]);
        }
        dir
    }
}

/// The agent's last message.
fn said(engine: &Engine, key: SessionKey, prompt: &str) -> String {
    block_on(engine.prompt_text(key, prompt.into())).unwrap();
    block_on(engine.session(key))
        .unwrap()
        .unwrap()
        .entries
        .into_iter()
        .rev()
        .find_map(|entry| match entry.entry {
            Entry::Message {
                role: MessageRole::Agent,
                text,
                ..
            } => Some(text),
            _ => None,
        })
        .unwrap_or_default()
}

fn basic(token: &str) -> String {
    base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("x-access-token:{token}"),
    )
}

/// A session at a pull request's head works in a worktree of its own, on a new branch, under
/// Gargouille's root; its agent runs there and is given no token, in no form; no token is written
/// anywhere.
#[test]
fn a_session_works_at_a_changes_head_and_its_agent_gets_no_token() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();

    let worktree = block_on(engine.worktree(key)).unwrap().unwrap();
    assert!(worktree.created);
    assert!(worktree.path.starts_with(setup.root()), "{}", worktree.path.display());
    assert_ne!(worktree.path, worktree.clone);
    let branch = worktree.branch.clone().unwrap();
    assert!(branch.starts_with("gargouille/"), "{branch}");
    assert_eq!(
        setup.git(&worktree.path, &["rev-parse", "HEAD"]),
        setup.git(&setup.bare(), &["rev-parse", "refs/pull/7/head"])
    );
    assert_eq!(setup.git(&worktree.path, &["branch", "--show-current"]), branch);
    let summary = block_on(engine.session(key)).unwrap().unwrap().summary;
    assert_eq!(summary.folder, worktree.path);
    // The fetch's own ref is not left behind (only where the session started is marked); the
    // clone's checkout is untouched.
    assert_eq!(
        setup.git(
            &setup.clone,
            &["for-each-ref", "--format=%(refname)", "refs/gargouille/"]
        ),
        format!("refs/gargouille/{}/base", key.0)
    );
    assert_eq!(setup.git(&setup.clone, &["branch", "--show-current"]), "main");

    let environment = said(&engine, key, "env");
    assert!(
        environment.contains("GIT_CONFIG_NOSYSTEM=1"),
        "the agent said its environment"
    );
    for secret in [
        TOKEN.to_owned(),
        WRITE_TOKEN.to_owned(),
        basic(TOKEN),
        basic(WRITE_TOKEN),
    ] {
        assert!(!environment.contains(&secret), "the agent got a token");
    }
    assert!(!environment.contains("extraHeader") && !environment.contains("GIT_CONFIG_KEY"));
    drop(engine);
    for secret in [
        TOKEN.to_owned(),
        WRITE_TOKEN.to_owned(),
        basic(TOKEN),
        basic(WRITE_TOKEN),
    ] {
        assert_eq!(files_holding(&setup.dir.0, secret.as_bytes()), Vec::<PathBuf>::new());
        assert_eq!(
            files_holding(&setup.scratch.dir.0, secret.as_bytes()),
            Vec::<PathBuf>::new()
        );
    }
}

/// At the default branch, as the forge has it; or in the clone itself, nothing created.
#[test]
fn a_session_works_at_the_default_branch_or_in_the_clone_itself() {
    let setup = Setup::new();
    let engine = setup.engine();

    let at_main = setup.start(&engine, "fake", WorktreeAt::DefaultBranch).unwrap();
    let worktree = block_on(engine.worktree(at_main)).unwrap().unwrap();
    assert_eq!(
        setup.git(&worktree.path, &["rev-parse", "HEAD"]),
        setup.git(&setup.bare(), &["rev-parse", "refs/heads/main"])
    );

    let in_clone = setup.start(&engine, "fake", WorktreeAt::Clone).unwrap();
    let worktree = block_on(engine.worktree(in_clone)).unwrap().unwrap();
    assert!(!worktree.created && worktree.branch.is_none());
    assert_eq!(
        std::fs::canonicalize(&worktree.path).unwrap(),
        std::fs::canonicalize(&setup.clone).unwrap()
    );
    // A session without one does not work in git.
    let plain = block_on(engine.start_session("fake".into(), setup.clone.clone(), StartOptions::default())).unwrap();
    assert_eq!(block_on(engine.worktree(plain)).unwrap(), None);
    assert!(matches!(
        block_on(engine.snapshots(plain)),
        Err(crate::Error::NoWorktree(key)) if key == plain
    ));
}

/// What the app asks before offering git: whether a connection's repositories are reached, and
/// the default branch a pull request goes into.
#[test]
fn the_app_reads_whether_git_reaches_a_connection_and_its_default_branch() {
    let setup = Setup::new();
    let engine = setup.engine();
    assert!(engine.reaches_with_git("forge"));
    assert!(!engine.reaches_with_git("nowhere"));
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    assert_eq!(block_on(engine.default_branch(key)).unwrap(), "main");
    let plain = block_on(engine.start_session("fake".into(), setup.clone.clone(), StartOptions::default())).unwrap();
    assert!(matches!(
        block_on(engine.default_branch(plain)),
        Err(crate::Error::NoWorktree(session)) if session == plain
    ));
}

/// A start that fails leaves no worktree, branch or ref behind.
#[test]
fn a_failed_start_leaves_no_worktree_behind() {
    let setup = Setup::new();
    let engine = setup.engine();
    assert!(setup.start(&engine, "missing", WorktreeAt::Change(7)).is_err());
    assert!(setup.start(&engine, "fake", WorktreeAt::Change(99)).is_err());
    assert_eq!(setup.git(&setup.clone, &["branch", "--list", "gargouille/*"]), "");
    assert_eq!(setup.git(&setup.clone, &["for-each-ref", "refs/gargouille/"]), "");
    assert_eq!(
        setup
            .git(&setup.clone, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
    let left = std::fs::read_dir(setup.root().join("worktrees")).map_or(0, Iterator::count);
    assert_eq!(left, 0);
}

/// Each turn's end snapshots the worktree, once something changed; diffs between them.
#[test]
fn a_turns_end_snapshots_the_worktree() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    let head = setup.git(&path, &["rev-parse", "HEAD"]);

    std::fs::write(path.join("notes.txt"), "the agent's notes\n").unwrap();
    said(&engine, key, "hello");
    let snapshots = block_on(engine.snapshots(key)).unwrap();
    assert_eq!(snapshots.iter().map(|s| s.number).collect::<Vec<_>>(), [1]);
    said(&engine, key, "hello");
    assert_eq!(block_on(engine.snapshots(key)).unwrap().len(), 1, "nothing changed");
    std::fs::write(path.join("notes.txt"), "more notes\n").unwrap();
    said(&engine, key, "hello");
    assert_eq!(block_on(engine.snapshots(key)).unwrap().len(), 2);

    let first = block_on(engine.snapshot_diff(key, SnapshotPoint::Base, SnapshotPoint::Snapshot(1))).unwrap();
    assert!(first.contains("+the agent's notes"), "{first}");
    let second = block_on(engine.snapshot_diff(key, SnapshotPoint::Snapshot(1), SnapshotPoint::Snapshot(2))).unwrap();
    assert!(second.contains("+more notes"), "{second}");
    assert_eq!(setup.git(&path, &["rev-parse", "HEAD"]), head);
    assert_eq!(setup.git(&path, &["status", "--porcelain"]), "?? notes.txt");
}

/// How many snapshots of `key` were published as changes since `changes` last looked.
fn snapshots_published(changes: &mut tokio::sync::broadcast::Receiver<crate::Commit>, key: SessionKey) -> usize {
    let mut published = 0;
    loop {
        match changes.try_recv() {
            Ok(commit) => {
                published += commit
                    .changes
                    .iter()
                    .filter(|change| change.entity == Changed::Snapshot && change.key == key.0.to_string())
                    .count();
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return published,
            Err(error) => panic!("changes not followed: {error}"),
        }
    }
}

/// A snapshot taken at a turn's end is published as a change, before the snapshots can be read;
/// a turn that changed nothing publishes none.
#[test]
fn a_turns_end_snapshot_is_published() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    let mut changes = engine.changes();

    std::fs::write(path.join("notes.txt"), "the agent's notes\n").unwrap();
    said(&engine, key, "hello");
    assert_eq!(block_on(engine.snapshots(key)).unwrap().len(), 1);
    assert_eq!(snapshots_published(&mut changes, key), 1);

    said(&engine, key, "hello");
    assert_eq!(block_on(engine.snapshots(key)).unwrap().len(), 1, "nothing changed");
    assert_eq!(snapshots_published(&mut changes, key), 0);
}

/// Deleting a session removes the worktree Gargouille created, its branch and its snapshots;
/// never the clone. A session only detached keeps its worktree.
#[test]
fn a_worktree_goes_with_its_session_never_the_clone() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let in_clone = setup.start(&engine, "fake", WorktreeAt::Clone).unwrap();
    let worktree = block_on(engine.worktree(key)).unwrap().unwrap();
    std::fs::write(worktree.path.join("notes.txt"), "notes\n").unwrap();
    std::fs::write(setup.clone.join("mine.txt"), "the user's\n").unwrap();
    said(&engine, key, "hello");
    said(&engine, in_clone, "hello");
    assert_eq!(block_on(engine.snapshots(in_clone)).unwrap().len(), 1);

    // Detached: it stays.
    drop(engine);
    let engine = setup.engine();
    assert!(worktree.path.join("notes.txt").exists());

    block_on(engine.delete_session(key)).unwrap();
    block_on(engine.delete_session(in_clone)).unwrap();
    assert!(!worktree.path.exists());
    assert_eq!(setup.git(&setup.clone, &["branch", "--list", "gargouille/*"]), "");
    assert_eq!(setup.git(&setup.clone, &["for-each-ref", "refs/gargouille/"]), "");
    assert!(setup.clone.join("mine.txt").exists() && setup.clone.join("README.md").exists());
}

/// Before deleting a session, what its worktree would lose: nothing for a worktree just made
/// (at a pull request's head, on no branch the clone tracks) nor for the clone itself; changes
/// not committed and untracked files; commits never pushed, saved once Gargouille pushes them.
#[test]
fn deleting_a_session_tells_what_its_worktree_would_lose() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let in_clone = setup.start(&engine, "fake", WorktreeAt::Clone).unwrap();
    let worktree = block_on(engine.worktree(key)).unwrap().unwrap();
    let path = worktree.path.clone();
    assert_eq!(block_on(engine.unsaved_work(key)).unwrap(), None);

    std::fs::write(path.join("README.md"), "widget, changed\n").unwrap();
    std::fs::write(path.join("notes.txt"), "notes\n").unwrap();
    std::fs::write(setup.clone.join("mine.txt"), "the user's\n").unwrap();
    let work = block_on(engine.unsaved_work(key)).unwrap().unwrap();
    assert_eq!(work.branch, worktree.branch);
    assert_eq!((work.changed, work.untracked, work.unpushed), (1, 1, 0));
    // The clone stays with its session deleted: nothing of it is lost.
    assert_eq!(block_on(engine.unsaved_work(in_clone)).unwrap(), None);

    setup.git(&path, &["add", "-A"]);
    setup.git(&path, &["commit", "-qm", "the fix"]);
    let work = block_on(engine.unsaved_work(key)).unwrap().unwrap();
    assert_eq!((work.changed, work.untracked, work.unpushed), (0, 0, 1));

    block_on(engine.push(
        key,
        PushOptions {
            branch: "fix-cache".into(),
            open_change: None,
        },
    ))
    .unwrap();
    assert_eq!(block_on(engine.unsaved_work(key)).unwrap(), None);

    // What it would lose was told; it goes all the same, with what tells it was pushed.
    std::fs::write(path.join("later.txt"), "later\n").unwrap();
    assert!(block_on(engine.unsaved_work(key)).unwrap().is_some());
    block_on(engine.delete_session(key)).unwrap();
    assert!(!path.exists());
    let refs = format!("refs/gargouille/{}/", key.0);
    assert_eq!(setup.git(&setup.clone, &["for-each-ref", refs.as_str()]), "");
    assert_eq!(block_on(engine.unsaved_work(key)).unwrap(), None);
}

/// A connection's repositories are listed once and cached: read again when the cache is older
/// than [`crate::REPOSITORIES_FRESH`], or when the user asks. A path Gargouille's git would
/// refuse is left out.
#[test]
fn a_connections_repositories_are_cached_and_read_again_when_stale_or_asked() {
    use std::sync::atomic::Ordering;
    let setup = Setup::new();
    let engine = setup.engine();
    let listed = || setup.forge.listed.load(Ordering::SeqCst);

    let first = block_on(engine.repositories("forge".into(), false)).unwrap();
    let paths: Vec<&str> = first.repositories.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["acme/widget", "acme/api"]);
    assert_eq!(listed(), 1);
    assert_eq!(block_on(engine.repositories("forge".into(), false)).unwrap(), first);
    assert_eq!(listed(), 1, "fresh: from the cache");

    block_on(engine.repositories("forge".into(), true)).unwrap();
    assert_eq!(listed(), 2, "asked: read again");

    let stale = Timestamp(Timestamp::now().0 - i64::try_from(crate::REPOSITORIES_FRESH.as_millis()).unwrap() - 1);
    let repositories = first.repositories.clone();
    engine
        .shared
        .store
        .write(|w| w.set_repositories("forge", &repositories, stale))
        .unwrap();
    block_on(engine.repositories("forge".into(), false)).unwrap();
    assert_eq!(listed(), 3, "stale: read again");

    assert!(block_on(engine.repositories("nowhere".into(), false)).is_err());
}

/// A repository is cloned on demand under the root, from the forge (a local bare repository):
/// before, it is not there; after, its clone is.
#[test]
fn a_repository_is_cloned_on_demand_under_the_root() {
    let setup = Setup::new();
    let engine = setup.engine();
    assert_eq!(
        block_on(engine.cloned("forge".into(), "acme/widget".into())).unwrap(),
        None
    );
    let path = block_on(engine.clone_repository("forge".into(), "acme/widget".into())).unwrap();
    assert!(path.starts_with(setup.root().join("clones").join("forge")));
    assert!(path.join("README.md").exists());
    assert_eq!(
        block_on(engine.cloned("forge".into(), "acme/widget".into())).unwrap(),
        Some(path)
    );
    assert!(block_on(engine.cloned("forge".into(), "acme/../x".into())).is_err());
}

/// Where a repository not cloned would go, as the picker lists it.
fn destination_of(engine: &crate::Engine, repository: &str) -> PathBuf {
    block_on(engine.repository_choices(false))
        .unwrap()
        .into_iter()
        .find_map(|choice| match choice {
            RepositoryChoice::NotCloned {
                repository: listed,
                destination,
                ..
            } if listed.path == repository => Some(destination),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{repository} listed, not cloned"))
}

/// Clones `repository` as a session's start does, stopped when the handle is dropped.
fn clone_for_session(engine: &Engine, repository: &'static str) -> crate::Handle<PathBuf> {
    let (mut answer, handle) = crate::Handle::pair();
    let shared = Arc::clone(&engine.shared);
    engine.runtime().spawn(async move {
        let cloned = crate::git::clone_for_session(&shared, "forge", repository, answer.given_up_at_last()).await;
        if let Some(cloned) = cloned {
            answer.send(cloned.map(|cloned| cloned.path));
        }
    });
    handle
}

/// A repository picked for a new session is cloned where the user keeps theirs: under the first
/// clone root there is, by its forge's host (its connection, for a forge with no host) and its
/// path there; said by the picker's list before, found among the clones after; picked again,
/// the clone there is used. With no clone root there, it goes with Gargouille's own.
#[test]
fn a_repository_picked_for_a_session_is_cloned_under_the_first_clone_root_by_its_forge() {
    let setup = Setup::new();
    let engine = setup.engine();
    // No root there yet: Gargouille's own clones.
    assert_eq!(
        destination_of(&engine, "acme/widget"),
        setup.root().join("clones/forge/acme/widget")
    );
    std::fs::create_dir_all(setup.code()).unwrap();
    let destination = destination_of(&engine, "acme/widget");
    assert_eq!(destination, setup.code().join("forge/acme/widget"));
    // Said for any repository of the connection, listed or not (an item's).
    assert_eq!(
        block_on(engine.clone_destination("forge".into(), "acme/widget".into())).unwrap(),
        destination
    );
    assert!(block_on(engine.clone_destination("forge".into(), "acme/../x".into())).is_err());
    assert!(!destination.exists(), "nothing cloned before it is asked");

    let path = block_on(clone_for_session(&engine, "acme/widget")).unwrap();
    assert_eq!(path, destination);
    assert!(path.join("README.md").exists());
    let clones = block_on(engine.local_clones(false)).unwrap();
    assert!(
        clones.iter().any(|clone| clone.path == path
            && clone.repositories.iter().any(|found| found.repository == "acme/widget")),
        "the new clone is among the user's at once: {clones:?}"
    );
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1,
        "nothing beside it: no temporary folder left"
    );
    // Asked again: the clone there is used.
    let again = block_on(clone_for_session(&engine, "acme/widget")).unwrap();
    assert_eq!(again, path);
}

/// A clone is never made inside another clone, nor over a folder that is not a clone of that
/// very repository: it is refused, said why, and nothing is written.
#[test]
fn a_clone_for_a_session_never_goes_inside_a_clone_nor_over_another_folder() {
    let setup = Setup::new();
    // The user keeps a clone where the forge's folder would be.
    let base = setup.forge.base_url.clone();
    setup.user_repository("forge", &[("origin", &format!("{base}acme/api.git"))]);
    let engine = setup.engine();
    let inside = block_on(clone_for_session(&engine, "acme/widget"));
    let said = inside.expect_err("not inside a clone").to_string();
    assert!(said.contains("is a clone"), "{said}");
    assert!(!setup.code().join("forge/acme").exists(), "nothing written in it");

    // A clone of another repository where it would go.
    let setup = Setup::new();
    let other = setup.user_repository("forge/acme/widget", &[("origin", "https://elsewhere.test/a/b.git")]);
    let engine = setup.engine();
    let over = block_on(clone_for_session(&engine, "acme/widget"));
    let said = over.expect_err("not over another clone").to_string();
    assert!(said.contains("not a clone of acme/widget"), "{said}");
    assert!(!other.join("README.md").exists(), "left as it was");
}

/// Dropped while it clones (a draft closed, Stop), the clone stops and leaves nothing: no folder
/// where it was going, no temporary one beside it.
#[cfg(unix)]
#[test]
fn a_clone_for_a_session_given_up_stops_and_leaves_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    std::fs::create_dir_all(setup.code()).unwrap();
    // `git clone` makes its folder, then takes long; anything else is git's.
    let git = gargouille_platform::find_program("git").unwrap();
    let sleep = gargouille_platform::find_program("sleep").unwrap();
    let script = setup.dir.0.join("slow-git");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do [ \"$arg\" = clone ] && {{ for last; do :; done; mkdir -p \"$last\"; exec '{sleep}' 600; }}; done\nexec '{git}' \"$@\"\n",
            sleep = sleep.display(),
            git = git.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sources = "version = 1\n\n[[connection]]\nid = \"forge\"\nkind = \"forge\"\nurl = \"https://forge.test\"\n";
    let engine = setup.engine_with(sources, Arc::new(ForgeTokens), Some(script));
    let cloning = clone_for_session(&engine, "acme/widget");
    let under = setup.code().join("forge/acme");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(&under).map_or(0, Iterator::count) == 0 {
        assert!(std::time::Instant::now() < deadline, "the clone started");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(cloning);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(&under).map_or(0, Iterator::count) > 0 {
        assert!(std::time::Instant::now() < deadline, "what it made is removed");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!under.join("widget").exists());
}

/// On the user's click: the worktree's branch is pushed with Gargouille's token, logged, and a
/// pull request opened through the source, logged after it and linked to the session.
#[test]
fn pushing_and_opening_a_change_on_the_users_click() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::DefaultBranch).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    std::fs::write(path.join("fix.rs"), "fn fixed() {}\n").unwrap();
    setup.git(&path, &["add", "-A"]);
    setup.git(&path, &["commit", "-qm", "the fix"]);

    let pushed = block_on(engine.push(
        key,
        PushOptions {
            branch: "fix-cache".into(),
            open_change: Some(OpenChange {
                title: "Fix the cache".into(),
                body: "From a session.".into(),
                base: "main".into(),
            }),
        },
    ))
    .unwrap();

    assert_eq!(pushed.branch, "fix-cache");
    assert_eq!(pushed.change, Some(change(33)));
    assert_eq!(pushed.url.as_deref(), Some("https://forge.test/acme/widget/pull/33"));
    assert_eq!(
        setup.git(&setup.bare(), &["rev-parse", "refs/heads/fix-cache"]),
        setup.git(&path, &["rev-parse", "HEAD"])
    );
    let opened = setup.forge.opened.lock().unwrap().clone();
    assert_eq!(
        opened,
        [(
            "acme/widget".to_owned(),
            ChangeRequest {
                head: "fix-cache".into(),
                base: "main".into(),
                title: "Fix the cache".into(),
                body: "From a session.".into(),
            }
        )]
    );
    let links = block_on(engine.session_links(key)).unwrap();
    assert_eq!(
        links
            .iter()
            .map(|link| (link.item.clone(), link.state, link.found))
            .collect::<Vec<_>>(),
        [(change(33), LinkState::Linked, LinkFound::Opened)]
    );
    let writes = engine.shared.store.read(|r| r.writes(10)).unwrap();
    let logged: Vec<(&str, &str, &str, bool)> = writes
        .iter()
        .rev()
        .map(|write| {
            (
                write.action.as_str(),
                write.key.as_str(),
                write.status.as_str(),
                write.parent.is_some(),
            )
        })
        .collect();
    assert_eq!(
        logged,
        [
            ("push", "forge:forge.test/acme/widget", "ok", false),
            ("open_change", "forge:forge.test/acme/widget", "ok", true),
        ]
    );
    // A bad branch name is refused before anything is sent.
    assert!(
        block_on(engine.push(
            key,
            PushOptions {
                branch: "-bad".into(),
                open_change: None,
            }
        ))
        .is_err()
    );
}

/// At a turn's end, the pull requests named in its tool calls are offered, stored, and published
/// as a change of the session; the user links or dismisses each; one dismissed is not offered
/// again; none is linked by itself.
#[test]
fn links_found_at_a_turns_end_wait_for_the_user() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let mut changes = engine.changes();

    said(
        &engine,
        key,
        "tool opened https://forge.test/acme/widget/pull/12 (see also #3)",
    );
    let links = block_on(engine.session_links(key)).unwrap();
    assert_eq!(
        links
            .iter()
            .map(|link| (link.item.clone(), link.state, link.found))
            .collect::<Vec<_>>(),
        [(change(12), LinkState::Suggested, LinkFound::Named)]
    );
    let published = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .any(|change| change.entity == Changed::Session && change.key == key.0.to_string());
    assert!(published);

    said(&engine, key, "tool opened https://forge.test/acme/widget/pull/21");
    // Once the turn's end is done.
    let links = block_on(engine.session_links(key)).unwrap();
    assert!(
        links.iter().any(|link| link.item == change(21)
            && link.state == LinkState::Suggested
            && link.found == LinkFound::Named),
        "{links:?}"
    );
    block_on(engine.link_item(key, change(12))).unwrap();
    block_on(engine.dismiss_link(key, change(21))).unwrap();
    said(&engine, key, "tool again https://forge.test/acme/widget/pull/12");
    let links = block_on(engine.session_links(key)).unwrap();
    assert_eq!(
        links
            .iter()
            .map(|link| (link.item.clone(), link.state, link.found))
            .collect::<Vec<_>>(),
        [
            (change(12), LinkState::Linked, LinkFound::Named),
            (change(21), LinkState::Dismissed, LinkFound::Named),
        ]
    );
}

/// The agent commits its change during the first turn and leaves nothing uncommitted: the turn's
/// end snapshots it all the same, and the diff from the session's start shows the commit.
#[test]
fn a_commit_made_during_the_first_turn_is_snapshotted() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    let start = setup.git(&path, &["rev-parse", "HEAD"]);

    std::fs::write(path.join("README.md"), "widget, committed by the agent\n").unwrap();
    said(&engine, key, "run git commit -qam agent-commit");
    assert_ne!(setup.git(&path, &["rev-parse", "HEAD"]), start, "the agent committed");
    assert_eq!(setup.git(&path, &["status", "--porcelain"]), "");

    let snapshots = block_on(engine.snapshots(key)).unwrap();
    assert_eq!(snapshots.iter().map(|s| s.number).collect::<Vec<_>>(), [1]);
    let since_start = block_on(engine.snapshot_diff(key, SnapshotPoint::Base, SnapshotPoint::Now)).unwrap();
    assert!(since_start.contains("+widget, committed by the agent"), "{since_start}");
    let first = block_on(engine.snapshot_diff(key, SnapshotPoint::Base, SnapshotPoint::Snapshot(1))).unwrap();
    assert!(first.contains("+widget, committed by the agent"), "{first}");
}

/// A commit and edits left uncommitted in the first turn: its snapshot holds both, from the
/// session's start.
#[test]
fn a_first_snapshot_holds_what_was_committed_and_what_was_not() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;

    std::fs::write(path.join("README.md"), "widget, committed by the agent\n").unwrap();
    std::fs::write(path.join("notes.txt"), "left uncommitted\n").unwrap();
    said(&engine, key, "run git commit -qam agent-commit");
    assert_eq!(setup.git(&path, &["status", "--porcelain"]), "?? notes.txt");

    let first = block_on(engine.snapshot_diff(key, SnapshotPoint::Base, SnapshotPoint::Snapshot(1))).unwrap();
    assert!(
        first.contains("+widget, committed by the agent") && first.contains("+left uncommitted"),
        "{first}"
    );
    // Nothing more since.
    said(&engine, key, "hello");
    assert_eq!(block_on(engine.snapshots(key)).unwrap().len(), 1);
}

/// The URLs of `numbers` in acme/widget, a line each.
fn listing_of(numbers: impl IntoIterator<Item = u64>) -> String {
    numbers.into_iter().fold(String::new(), |mut listing, number| {
        use std::fmt::Write as _;
        let _ = writeln!(listing, "https://forge.test/acme/widget/pull/{number}\tA change");
        listing
    })
}

/// The items offered to session `key`, in order.
fn offered(engine: &Engine, key: SessionKey) -> Vec<ItemKey> {
    block_on(engine.session_links(key))
        .unwrap()
        .into_iter()
        .filter(|link| link.state == LinkState::Suggested)
        .map(|link| link.item)
        .collect()
}

/// A tool that lists pull requests (`gh pr list`, a log) is not work on them: what its output
/// lists is not offered, nor what one call gives a tool by the dozen (a changelog written). What
/// the agent names to a tool, and what an output names when it names a few (one created, one
/// viewed), are (#884).
#[test]
fn a_listing_in_a_tool_s_output_is_not_offered() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    std::fs::write(path.join("listing.txt"), listing_of(100..133)).unwrap();
    std::fs::write(path.join("four.txt"), listing_of(40..44)).unwrap();
    // One printed four times, and two more: three in all.
    std::fs::write(path.join("created.txt"), listing_of([50, 50, 50, 50, 51, 52])).unwrap();

    said(&engine, key, "run cat listing.txt");
    said(&engine, key, "run cat four.txt");
    assert!(offered(&engine, key).is_empty(), "37 listed, none worked on");

    // Printed by the tool, named nowhere else: a few is the tool's work.
    said(&engine, key, "run cat created.txt");
    assert_eq!(offered(&engine, key), [change(50), change(51), change(52)]);

    // Named by the agent to its tool, whatever the tool printed (a listing here).
    said(
        &engine,
        key,
        "run cat listing.txt https://forge.test/acme/widget/pull/12",
    );
    assert!(offered(&engine, key).contains(&change(12)));

    // A dozen given to one call (a changelog written): not work on each.
    let dozen = listing_of(60..72).replace(['\n', '\t'], " ");
    said(&engine, key, &format!("tool {dozen}"));
    assert!(
        !offered(&engine, key).contains(&change(60)),
        "{:?}",
        offered(&engine, key)
    );
}

/// What a turn offered is linked, or dismissed, all at once: one write; dismissed, none comes
/// back (#884).
#[test]
fn what_a_turn_offered_is_linked_or_dismissed_all_at_once() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    said(
        &engine,
        key,
        "tool opened https://forge.test/acme/widget/pull/12 and https://forge.test/acme/widget/pull/13",
    );
    // Read once the turn's end wrote them: what is told from now on is this test's.
    assert_eq!(offered(&engine, key), [change(12), change(13)]);
    let mut changes = changes_from_now(&engine);
    block_on(engine.link_items(key, vec![change(12), change(13)])).unwrap();
    let commits: Vec<_> = std::iter::from_fn(|| changes.try_recv().ok()).collect();
    assert_eq!(commits.len(), 1, "one write");
    assert_eq!(
        commits[0]
            .changes
            .iter()
            .filter(|change| change.entity == Changed::Session)
            .count(),
        1
    );
    assert!(block_on(engine.link_items(key, Vec::new())).is_ok(), "nothing to link");
    assert!(
        std::iter::from_fn(|| changes.try_recv().ok()).next().is_none(),
        "nothing to link: nothing written"
    );
    said(&engine, key, "tool opened https://forge.test/acme/widget/pull/14");
    said(&engine, key, "tool opened https://forge.test/acme/widget/pull/15");
    block_on(engine.dismiss_links(key, vec![change(14), change(15)])).unwrap();
    said(
        &engine,
        key,
        "tool again https://forge.test/acme/widget/pull/14 https://forge.test/acme/widget/pull/15",
    );
    let links: Vec<_> = block_on(engine.session_links(key))
        .unwrap()
        .into_iter()
        .map(|link| (link.item, link.state))
        .collect();
    assert_eq!(
        links,
        [
            (change(12), LinkState::Linked),
            (change(13), LinkState::Linked),
            (change(14), LinkState::Dismissed),
            (change(15), LinkState::Dismissed),
        ],
        "dismissed, not offered again"
    );
}

/// A token store whose keychain is locked: connecting fails.
#[cfg(unix)]
struct LockedTokens;

#[cfg(unix)]
impl TokenStore for LockedTokens {
    fn get<'a>(&'a self, _account: &'a str) -> BoxFuture<'a, crate::Result<Option<String>>> {
        Box::pin(async { Err(crate::Error::Secrets("the keychain is locked".into())) })
    }
}

/// A token store without any token.
#[cfg(unix)]
struct NoTokens;

#[cfg(unix)]
impl TokenStore for NoTokens {
    fn get<'a>(&'a self, _account: &'a str) -> BoxFuture<'a, crate::Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }
}

/// Git, wrapped: each run's arguments and whether it got a header, written down.
#[cfg(unix)]
fn logging_git(scratch: &Scratch) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;

    let log = scratch.path("git-runs.log");
    let wrapper = scratch.path("logging-git");
    let real = gargouille_platform::find_program("git").unwrap();
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho \"$* [${{GIT_CONFIG_KEY_0:-no header}}]\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    (wrapper, log)
}

#[cfg(unix)]
const TOKEN_CONNECTION: &str =
    "version = 1\n\n[[connection]]\nid = \"forge\"\nkind = \"forge\"\nurl = \"https://forge.test\"\n";

/// What a push marks pushed is what it pushed: a commit made while it runs (git wrapped to
/// commit just before it pushes) is pushed by none, and still counted unpushed.
#[cfg(unix)]
#[test]
fn a_commit_made_while_pushing_is_not_marked_pushed() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let wrapper = setup.scratch.path("committing-git");
    let real = gargouille_platform::find_program("git").unwrap();
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" push \"*) '{real}' commit -q --allow-empty -m meanwhile ;; esac\nexec '{real}' \"$@\"\n",
            real = real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sources = "version = 1\n\n[[connection]]\nid = \"forge\"\nkind = \"forge\"\nurl = \"https://forge.test\"\n";
    let engine = setup.engine_with(sources, Arc::new(ForgeTokens), Some(wrapper));
    let key = setup.start(&engine, "fake", WorktreeAt::DefaultBranch).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    std::fs::write(path.join("fix.rs"), "fn fixed() {}\n").unwrap();
    setup.git(&path, &["add", "-A"]);
    setup.git(&path, &["commit", "-qm", "the fix"]);
    let fix = setup.git(&path, &["rev-parse", "HEAD"]);

    block_on(engine.push(
        key,
        PushOptions {
            branch: "fix-cache".into(),
            open_change: None,
        },
    ))
    .unwrap();

    assert_eq!(setup.git(&setup.bare(), &["rev-parse", "refs/heads/fix-cache"]), fix);
    assert_eq!(setup.git(&path, &["log", "-1", "--format=%s"]), "meanwhile");
    let work = block_on(engine.unsaved_work(key))
        .unwrap()
        .expect("the commit made meanwhile");
    assert_eq!(work.unpushed, 1);
}

/// What deleting would lose names the branch the worktree is on now (the agent may have made
/// another), none when it is on no branch.
#[test]
fn unsaved_work_names_the_branch_checked_out_now() {
    let setup = Setup::new();
    let engine = setup.engine();
    let key = setup.start(&engine, "fake", WorktreeAt::DefaultBranch).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    std::fs::write(path.join("notes.txt"), "notes\n").unwrap();
    setup.git(&path, &["switch", "-q", "-c", "agent-made"]);
    let work = block_on(engine.unsaved_work(key)).unwrap().unwrap();
    assert_eq!(work.branch.as_deref(), Some("agent-made"));
    setup.git(&path, &["switch", "-q", "--detach"]);
    let work = block_on(engine.unsaved_work(key)).unwrap().unwrap();
    assert_eq!(work.branch, None);
}

/// A connection authenticated by a token that did not connect, or has no token: nothing reaches
/// its forge, unauthenticated or not; each says it is not connected.
#[cfg(unix)]
#[test]
fn a_token_connection_without_its_token_reaches_nothing() {
    let cases: [(&str, Arc<dyn TokenStore>); 2] =
        [("locked", Arc::new(LockedTokens)), ("no token", Arc::new(NoTokens))];
    for (case, tokens) in cases {
        let setup = Setup::new();
        let (wrapper, log) = logging_git(&setup.scratch);
        let engine = setup.engine_with(TOKEN_CONNECTION, tokens, Some(wrapper));
        for at in [WorktreeAt::Change(7), WorktreeAt::DefaultBranch, WorktreeAt::Clone] {
            let started = setup.start(&engine, "fake", at);
            assert!(
                matches!(started, Err(crate::Error::NotConnected(_))),
                "{case}, {at:?}: {started:?}"
            );
        }
        let cloned = block_on(engine.clone_repository("forge".into(), "acme/widget".into()));
        assert!(
            matches!(cloned, Err(crate::Error::NotConnected(_))),
            "{case}: {cloned:?}"
        );
        let ran = std::fs::read_to_string(&log).unwrap_or_default();
        let base = &setup.forge.base_url;
        assert!(
            ran.lines().all(|line| !line.contains(base.as_str())),
            "{case}: git reached the forge: {ran}"
        );
        assert!(!setup.root().join("clones").exists());
    }
}

/// A public connection (`auth = "none"`) reaches its forge without credentials.
#[cfg(unix)]
#[test]
fn a_public_connection_reaches_its_forge_without_credentials() {
    let setup = Setup::new();
    let (wrapper, log) = logging_git(&setup.scratch);
    let sources = format!("{TOKEN_CONNECTION}auth = \"none\"\n");
    let engine = setup.engine_with(&sources, Arc::new(NoTokens), Some(wrapper));
    let key = setup.start(&engine, "fake", WorktreeAt::DefaultBranch).unwrap();
    let worktree = block_on(engine.worktree(key)).unwrap().unwrap();
    assert_eq!(
        setup.git(&worktree.path, &["rev-parse", "HEAD"]),
        setup.git(&setup.bare(), &["rev-parse", "refs/heads/main"])
    );
    setup.start(&engine, "fake", WorktreeAt::Clone).unwrap();
    let cloned = block_on(engine.clone_repository("forge".into(), "acme/widget".into())).unwrap();
    assert!(cloned.join("README.md").exists());
    let ran = std::fs::read_to_string(&log).unwrap();
    assert!(ran.lines().any(|line| line.contains("ls-remote")), "{ran}");
    assert!(ran.lines().all(|line| line.ends_with("[no header]")), "{ran}");
}

/// Whether `holds` holds within a few seconds: what the agent tells is being handled meanwhile.
fn eventually(holds: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if holds() {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The exit status of `session`'s terminal `id` is stored.
fn exited(engine: &Engine, key: SessionKey, id: &str) -> bool {
    block_on(engine.session(key))
        .unwrap()
        .unwrap()
        .entries
        .into_iter()
        .any(|entry| matches!(entry.entry, Entry::Terminal(terminal) if terminal.id == id && terminal.exit.is_some()))
}

/// A session in a worktree whose agent, once its turn ended, follows up on its own with
/// `command`, step by step: the folder of the files that let it go on.
fn waiting_to_follow_up(setup: &Setup, engine: &Engine, command: &str) -> (SessionKey, PathBuf) {
    let key = setup.start(engine, "fake-v2", WorktreeAt::Change(7)).unwrap();
    let steps = setup.dir.0.join("steps");
    std::fs::create_dir(&steps).unwrap();
    said(engine, key, &format!("background-follow {} {command}", steps.display()));
    (key, steps)
}

fn links(engine: &Engine, key: SessionKey) -> Vec<(ItemKey, LinkState, LinkFound)> {
    block_on(engine.session_links(key))
        .unwrap()
        .into_iter()
        .map(|link| (link.item, link.state, link.found))
        .collect()
}

/// What an agent names to its tools in a follow-up of its own is offered once it ends, as at a
/// turn's end.
#[test]
fn what_a_follow_up_worked_on_is_offered_at_its_end() {
    let setup = Setup::new();
    let engine = setup.engine();
    let (key, steps) = waiting_to_follow_up(&setup, &engine, "echo https://forge.test/acme/widget/pull/21");

    std::fs::write(steps.join("start"), "").unwrap();
    assert!(eventually(|| engine.shared.sessions.follows_up(key)));
    std::fs::write(steps.join("run"), "").unwrap();
    std::fs::write(steps.join("end"), "").unwrap();

    assert!(eventually(|| !links(&engine, key).is_empty()));
    assert_eq!(
        links(&engine, key),
        [(change(21), LinkState::Suggested, LinkFound::Named)]
    );
}

/// What an agent says at the end of a follow-up of its own offers the items it names (#1026).
#[test]
fn what_a_follow_up_says_last_is_offered_at_its_end() {
    let setup = Setup::new();
    let engine = setup.engine();
    let link = format!("https://forge.test/acme/widget/pull/{READABLE}");
    let (key, steps) = waiting_to_follow_up(&setup, &engine, &format!("say I updated {link}"));

    std::fs::write(steps.join("start"), "").unwrap();
    std::fs::write(steps.join("run"), "").unwrap();
    std::fs::write(steps.join("end"), "").unwrap();

    assert!(eventually(|| !links(&engine, key).is_empty()));
    assert_eq!(
        links(&engine, key),
        [(change(READABLE), LinkState::Suggested, LinkFound::Named)]
    );
}

/// A prompt sent while the agent works on its own ends the follow-up there: what it named until
/// then is offered, though the user's message comes after it.
#[test]
fn a_prompt_during_a_follow_up_leaves_nothing_of_it_out() {
    let setup = Setup::new();
    let engine = setup.engine();
    let (key, steps) = waiting_to_follow_up(&setup, &engine, "echo https://forge.test/acme/widget/pull/12");

    std::fs::write(steps.join("start"), "").unwrap();
    assert!(eventually(|| engine.shared.sessions.follows_up(key)));
    std::fs::write(steps.join("run"), "").unwrap();
    assert!(eventually(|| ran(&engine, key, "follow-1-run")));
    assert_eq!(links(&engine, key), [], "it works still");

    said(&engine, key, "hello");
    assert_eq!(
        links(&engine, key),
        [(change(12), LinkState::Suggested, LinkFound::Named)]
    );
}

/// An agent that goes on by itself while the end of its turn is still dealt with (a snapshot that
/// takes long, #1074): what it does then is not offered with the turn, but once it is done.
#[test]
fn what_an_agent_does_after_its_turn_is_not_offered_with_it() {
    let setup = Setup::new();
    let engine = setup.engine();
    let ends = block_on(engine.shared.workspaces.hold_ends());
    let (key, steps) = waiting_to_follow_up(&setup, &engine, "echo https://forge.test/acme/widget/pull/12");
    std::fs::write(steps.join("start"), "").unwrap();
    std::fs::write(steps.join("run"), "").unwrap();
    assert!(eventually(|| ran(&engine, key, "follow-1-run")));

    drop(ends);
    // The turn's end is done once it lets go of the session's git.
    drop(block_on(engine.shared.workspaces.lock(key).lock_owned()));
    assert_eq!(links(&engine, key), [], "it works still");

    std::fs::write(steps.join("end"), "").unwrap();
    assert!(eventually(|| !links(&engine, key).is_empty()));
    assert_eq!(
        links(&engine, key),
        [(change(12), LinkState::Suggested, LinkFound::Named)]
    );
}

/// What a tool call of the turn is told after it, while its end is still dealt with, is written in
/// its place in the turn: it is not the turn's work for all that.
#[test]
fn what_a_turns_tool_call_says_after_it_is_not_offered_with_it() {
    use gargouille_model::agent::{ToolCall, ToolContent, Update};

    let setup = Setup::new();
    let engine = setup.engine();
    let ends = block_on(engine.shared.workspaces.hold_ends());
    let (key, steps) = waiting_to_follow_up(&setup, &engine, "echo done");
    assert!(ran(&engine, key, "follow-1"), "a tool call of the turn");
    engine.shared.transcripts.update(
        key,
        Arc::new(Update::ToolCall(ToolCall {
            id: "follow-1".into(),
            content: Some(vec![ToolContent::Text("https://forge.test/acme/widget/pull/12".into())]),
            ..ToolCall::default()
        })),
    );
    block_on(engine.shared.transcripts.flush());

    drop(ends);
    drop(block_on(engine.shared.workspaces.lock(key).lock_owned()));
    assert_eq!(links(&engine, key), []);

    // Told by the end of what the agent does next, it is offered then.
    for step in ["start", "run", "end"] {
        std::fs::write(steps.join(step), "").unwrap();
    }
    assert!(eventually(|| !links(&engine, key).is_empty()));
    assert_eq!(
        links(&engine, key),
        [(change(12), LinkState::Suggested, LinkFound::Named)]
    );
}

/// Tool call `id` is in the transcript of session `key`.
fn ran(engine: &Engine, key: SessionKey, id: &str) -> bool {
    block_on(engine.session(key))
        .unwrap()
        .unwrap()
        .entries
        .iter()
        .any(|entry| matches!(&entry.entry, Entry::ToolCall(call) if call.id == id))
}

/// `session`'s background list, as last stored, is empty: what the agent told after its work
/// ended was handled (the list goes before its idle state).
fn emptied(engine: &Engine, key: SessionKey) -> bool {
    block_on(engine.session(key)).unwrap().unwrap().summary.background == Some(Vec::new())
}

/// The snapshots' numbers.
fn numbers(engine: &Engine, key: SessionKey) -> Vec<u64> {
    block_on(engine.snapshots(key))
        .unwrap()
        .iter()
        .map(|snapshot| snapshot.number)
        .collect()
}

/// The background snapshots held back until released, then done: how many were attempted.
fn released(engine: &Engine) -> usize {
    engine.shared.workspaces.release_background();
    assert!(
        eventually(|| engine.shared.workspaces.background_settled()),
        "background snapshots pending"
    );
    engine.shared.workspaces.background_attempts()
}

/// An idle session whose background terminal writes a file in the worktree, then exits, gets a
/// new snapshot holding it, taken without touching `HEAD`, the index or a branch, and published
/// as a change.
#[test]
fn background_work_ending_while_idle_is_snapshotted() {
    let setup = Setup::new();
    let engine = setup.engine();
    engine.shared.workspaces.hold_background();
    let key = setup.start(&engine, "fake-v2", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    let head = setup.git(&path, &["rev-parse", "HEAD"]);
    let go = setup.dir.0.join("go");

    said(&engine, key, &format!("background-write {}", go.display()));
    // The turn's end is done (nothing changed yet): then the terminal writes, and exits.
    assert_eq!(numbers(&engine, key), Vec::<u64>::new());
    std::fs::write(&go, "").unwrap();
    assert!(eventually(|| exited(&engine, key, "write-1") && emptied(&engine, key)));
    assert!(path.join("background-1.txt").exists());

    let mut changes = engine.changes();
    assert_eq!(released(&engine), 1);
    // Published, while idle: nothing else tells a listener that it was taken.
    assert_eq!(snapshots_published(&mut changes, key), 1);
    assert_eq!(numbers(&engine, key), [1]);
    let diff = block_on(engine.snapshot_diff(key, SnapshotPoint::Base, SnapshotPoint::Snapshot(1))).unwrap();
    assert!(diff.contains("+written in the background"), "{diff}");
    assert_eq!(setup.git(&path, &["rev-parse", "HEAD"]), head);
    assert_eq!(setup.git(&path, &["status", "--porcelain"]), "?? background-1.txt");
    assert!(
        setup
            .git(&path, &["branch", "--show-current"])
            .starts_with("gargouille/")
    );
}

/// A background list emptying with nothing changed in the worktree gives no snapshot.
#[test]
fn background_work_ending_with_nothing_changed_gives_no_snapshot() {
    let setup = Setup::new();
    let engine = setup.engine();
    engine.shared.workspaces.hold_background();
    let key = setup.start(&engine, "fake-v2", WorktreeAt::Change(7)).unwrap();
    let go = setup.dir.0.join("go");

    said(&engine, key, &format!("background-build {}", go.display()));
    // The turn's end is done: then the build ends, while idle (not left to the turn's end).
    std::fs::write(&go, "").unwrap();
    assert!(eventually(|| exited(&engine, key, "build-1") && emptied(&engine, key)));
    let mut changes = engine.changes();
    // Looked at, once: nothing to keep, nothing published.
    assert_eq!(released(&engine), 1);
    assert_eq!(snapshots_published(&mut changes, key), 0);
    assert_eq!(numbers(&engine, key), Vec::<u64>::new());
}

/// Several items ending together give one snapshot, holding what each wrote.
#[test]
fn background_items_ending_together_give_one_snapshot() {
    let setup = Setup::new();
    let engine = setup.engine();
    engine.shared.workspaces.hold_background();
    let key = setup.start(&engine, "fake-v2", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    let go = setup.dir.0.join("go");

    said(&engine, key, &format!("background-batch {}", go.display()));
    assert_eq!(numbers(&engine, key), Vec::<u64>::new());
    std::fs::write(&go, "").unwrap();
    let ended = || (1..=3).all(|i| exited(&engine, key, &format!("batch-1-{i}")));
    assert!(eventually(|| ended() && emptied(&engine, key)));

    assert_eq!(released(&engine), 1, "one snapshot for the batch");
    assert_eq!(numbers(&engine, key), [1]);
    let diff = block_on(engine.snapshot_diff(key, SnapshotPoint::Base, SnapshotPoint::Snapshot(1))).unwrap();
    for i in 1..=3 {
        assert!(diff.contains(&format!("+batch-1-{i}")), "{diff}");
    }
    assert!(path.join("batch-1-3.txt").exists());
}

/// A turn starting before the background snapshot is taken cancels it: the turn's end snapshots
/// the worktree instead, and what changes after it waits for the next.
#[test]
fn a_turn_starting_cancels_the_pending_background_snapshot() {
    let setup = Setup::new();
    let engine = setup.engine();
    engine.shared.workspaces.hold_background();
    let key = setup.start(&engine, "fake-v2", WorktreeAt::Change(7)).unwrap();
    let path = block_on(engine.worktree(key)).unwrap().unwrap().path;
    let go = setup.dir.0.join("go");

    said(&engine, key, &format!("background-write {}", go.display()));
    assert_eq!(numbers(&engine, key), Vec::<u64>::new());
    std::fs::write(&go, "").unwrap();
    assert!(eventually(|| exited(&engine, key, "write-1") && emptied(&engine, key)));

    said(&engine, key, "hello");
    assert_eq!(numbers(&engine, key), [1], "the turn's end");
    std::fs::write(path.join("after.txt"), "after the turn\n").unwrap();
    assert_eq!(released(&engine), 0);
    assert_eq!(numbers(&engine, key), [1]);
}

/// Nothing for an agent speaking v1, for one whose list is not known, nor for a session without
/// a worktree.
#[test]
fn no_background_snapshot_without_a_known_list_or_a_worktree() {
    let setup = Setup::new();
    let engine = setup.engine();
    engine.shared.workspaces.hold_background();

    // v1: no background work, whatever ends.
    let v1 = setup.start(&engine, "fake", WorktreeAt::Change(7)).unwrap();
    said(&engine, v1, "tool ls");
    // Once the turn's end is done.
    assert_eq!(numbers(&engine, v1), Vec::<u64>::new());
    let path = block_on(engine.worktree(v1)).unwrap().unwrap().path;
    std::fs::write(path.join("notes.txt"), "notes\n").unwrap();

    // Listed, then not known (left out): its tool call ending changes nothing.
    let unknown = setup.start(&engine, "fake-v2", WorktreeAt::Change(7)).unwrap();
    said(&engine, unknown, "background-tool");
    said(&engine, unknown, "background-forget");
    assert_eq!(numbers(&engine, unknown), Vec::<u64>::new());
    let path = block_on(engine.worktree(unknown)).unwrap().unwrap().path;
    std::fs::write(path.join("notes.txt"), "notes\n").unwrap();
    block_on(engine.cancel_tool_call(unknown, "watch-1".into())).unwrap();
    assert!(eventually(|| emptied(&engine, unknown)));

    // No worktree: its build ending changes nothing.
    let plain = block_on(engine.start_session("fake-v2".into(), setup.clone.clone(), StartOptions::default())).unwrap();
    std::fs::write(setup.clone.join("mine.txt"), "the user's\n").unwrap();
    said(&engine, plain, "background-build");
    assert!(eventually(|| exited(&engine, plain, "build-1")));

    assert_eq!(released(&engine), 0);
    assert_eq!(numbers(&engine, v1), Vec::<u64>::new());
    assert_eq!(numbers(&engine, unknown), Vec::<u64>::new());
}

fn cloned(path: PathBuf, repositories: &[&str], gargouille: bool) -> LocalClone {
    LocalClone {
        path,
        repositories: repositories
            .iter()
            .map(|repository| SourceRepository {
                connection: "forge".into(),
                repository: (*repository).into(),
            })
            .collect(),
        gargouille,
    }
}

/// The user's clones are found under the roots given, within a bounded depth, hidden folders and
/// what is inside a clone left out; each matched by its remotes to a connection's repository
/// (`origin` first), or to none. Gargouille's own clones come after them.
#[test]
fn the_users_clones_are_found_under_the_roots_and_matched_by_their_remotes() {
    let setup = Setup::new();
    let base = setup.forge.base_url.clone();
    let widget = setup.code().join("acme/widget");
    std::fs::create_dir_all(widget.parent().unwrap()).unwrap();
    setup.git(
        &setup.dir.0,
        &[
            "clone",
            "-q",
            &format!("{base}acme/widget.git"),
            widget.to_str().unwrap(),
        ],
    );
    // A fork: its `origin` is elsewhere, its `upstream` the forge's.
    let api = format!("{base}acme/api.git");
    let fork = setup.user_repository(
        "fork",
        &[
            ("upstream", api.as_str()),
            ("origin", "https://elsewhere.test/me/api.git"),
        ],
    );
    let notes = setup.user_repository("notes", &[]);
    let deep = setup.user_repository("one/two/three", &[("origin", api.as_str())]);
    setup.user_repository("one/two/three-x/four", &[]);
    setup.user_repository(".hidden/secret", &[]);
    setup.user_repository("acme/widget/vendor/inner", &[]);
    // A linked worktree of the user's: its `.git` is a file. Nothing inside it is looked at.
    let review = setup.code().join("widget-review");
    setup.git(
        &widget,
        &["worktree", "add", "-q", "--detach", review.to_str().unwrap()],
    );
    setup.user_repository("widget-review/vendor/inner", &[]);
    // Gargouille's own clone, under its data directory.
    let own = setup.root().join("clones/forge/acme/api");
    std::fs::create_dir_all(&own).unwrap();
    setup.git(&own, &["init", "-q"]);
    let engine = setup.engine();

    let clones = block_on(engine.local_clones(false)).unwrap();
    assert_eq!(
        clones,
        [
            cloned(widget, &["acme/widget"], false),
            cloned(fork, &["acme/api"], false),
            cloned(notes, &[], false),
            cloned(deep, &["acme/api"], false),
            cloned(review, &["acme/widget"], false),
            cloned(own, &["acme/api"], true),
        ]
    );
}

/// A remote's URL is matched whatever its form: `https`, `ssh`, scp-like, with or without
/// `.git`, a user or a port, the host in any case.
#[test]
fn a_remote_is_matched_whatever_the_form_of_its_url() {
    let base = "https://forge.example/";
    for url in [
        "https://forge.example/acme/widget.git",
        "https://forge.example/acme/widget",
        "https://me@Forge.Example/acme/widget/",
        "ssh://git@forge.example:2222/acme/widget.git",
        "git@forge.example:acme/widget.git",
        "forge.example:acme/widget",
    ] {
        assert_eq!(
            crate::git::clones::repository_at(base, url).as_deref(),
            Some("acme/widget"),
            "{url}"
        );
    }
    for url in [
        "https://elsewhere.example/acme/widget.git",
        "https://forge.example/",
        "https://forge.example/acme/../widget.git",
        "/home/me/widget",
    ] {
        assert_eq!(crate::git::clones::repository_at(base, url), None, "{url}");
    }
    assert_eq!(
        crate::git::clones::repository_at("https://gitlab.example/", "git@gitlab.example:group/sub/app.git").as_deref(),
        Some("group/sub/app")
    );
    // A port of its own: an http remote at another port is another server; ssh is its own port.
    let at = |url| crate::git::clones::repository_at("https://forge.example:8443/", url);
    assert_eq!(
        at("https://forge.example:8443/acme/widget.git").as_deref(),
        Some("acme/widget")
    );
    assert_eq!(at("https://forge.example/acme/widget.git"), None, "443");
    assert_eq!(at("https://forge.example:3000/acme/widget.git"), None);
    assert_eq!(at("git@forge.example:acme/widget.git").as_deref(), Some("acme/widget"));
    assert_eq!(
        crate::git::clones::repository_at("https://forge.example/", "https://forge.example:443/acme/widget").as_deref(),
        Some("acme/widget"),
        "https's own port, written"
    );
}

/// Looking for clones is bounded in time: a git that never answers costs the remotes of the
/// clones it was asked about, not the list.
#[cfg(unix)]
#[test]
fn a_git_that_never_answers_does_not_hold_the_list() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let clone = setup.user_repository("widget", &[("origin", "https://elsewhere.test/a/b.git")]);
    // `git remote` hangs; anything else is git's.
    let git = gargouille_platform::find_program("git").unwrap();
    let sleep = gargouille_platform::find_program("sleep").unwrap();
    let script = setup.dir.0.join("hanging-git");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do [ \"$arg\" = remote ] && exec '{}' 600; done\nexec '{}' \"$@\"\n",
            sleep.display(),
            git.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sources = "version = 1\n\n[[connection]]\nid = \"forge\"\nkind = \"forge\"\nurl = \"https://forge.test\"\n";
    let engine = setup.engine_with(sources, Arc::new(ForgeTokens), Some(script));
    engine.shared.git.limit_clones(Duration::from_millis(500));
    let asked = std::time::Instant::now();
    let clones = block_on(engine.local_clones(true)).unwrap();
    assert!(asked.elapsed() < Duration::from_secs(10), "{:?}", asked.elapsed());
    assert_eq!(clones, [cloned(clone, &[], false)], "found, its remotes not read");
}

/// The picker's list: the clones first, then the repositories the connections list that no clone
/// is a remote of. The clones are cached: read again when asked, or in the background once
/// stale (published as a change), the cached list answering meanwhile.
#[test]
fn the_picker_lists_the_clones_then_the_repositories_not_cloned_and_follows_new_clones() {
    let setup = Setup::new();
    let base = setup.forge.base_url.clone();
    let widget = setup.user_repository("widget", &[("origin", &format!("{base}acme/widget.git"))]);
    let engine = setup.engine();
    let not_cloned = |path: &str| RepositoryChoice::NotCloned {
        connection: "forge".into(),
        repository: ListedRepository {
            path: path.into(),
            default_branch: Some("main".into()),
        },
        destination: setup.code().join("forge").join(path),
    };

    assert_eq!(
        block_on(engine.repository_choices(false)).unwrap(),
        [
            RepositoryChoice::Cloned(cloned(widget.clone(), &["acme/widget"], false)),
            not_cloned("acme/api"),
        ]
    );

    // A new clone of `acme/api`: the cached list answers until asked again.
    let api = setup.user_repository("api", &[("origin", &format!("{base}acme/api.git"))]);
    assert_eq!(block_on(engine.local_clones(false)).unwrap().len(), 1, "cached");
    assert_eq!(
        block_on(engine.repository_choices(true)).unwrap(),
        [
            RepositoryChoice::Cloned(cloned(api.clone(), &["acme/api"], false)),
            RepositoryChoice::Cloned(cloned(widget.clone(), &["acme/widget"], false)),
        ],
        "deduped by remote"
    );

    // Stale: the cached list answers at once, the new one is published once read.
    std::fs::remove_dir_all(&api).unwrap();
    engine.shared.git.age_clones();
    let mut changes = engine.changes();
    assert_eq!(
        block_on(engine.local_clones(false)).unwrap().len(),
        2,
        "stale, answered from the cache"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match changes.try_recv() {
            Ok(commit)
                if commit
                    .changes
                    .iter()
                    .any(|change| change.entity == Changed::LocalClones) =>
            {
                break;
            }
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the clones read again were not published"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("changes not followed: {error}"),
        }
    }
    assert_eq!(
        block_on(engine.local_clones(false)).unwrap(),
        [cloned(widget, &["acme/widget"], false)]
    );
}

/// Where session `key`'s bare references are read, as its tab reads it.
fn home(engine: &Engine, key: SessionKey) -> Option<gargouille_model::Container> {
    let round = block_on(engine.round(crate::RoundQuery {
        windows: vec![(key, gargouille_model::agent::Window::Last(1))],
        ..crate::RoundQuery::default()
    }))
    .unwrap();
    round.windows.into_iter().next().unwrap().home.unwrap()
}

/// A session's home is the only repository it was started with, its item's or the one it works
/// in; items linked since, or unlinked, leave it as it is (#1012).
#[test]
fn a_sessions_home_is_the_only_repository_it_was_started_with() {
    use gargouille_model::agent::SessionAbout;

    let setup = Setup::new();
    let engine = setup.engine();
    let item = |path: &str| ItemKey::change("forge", "forge.test", path, 7);
    let ticket = ItemKey::ticket("tickets", "tickets.test", "KEY-1");
    let widget = Some(item("acme/widget").into());
    let start = |in_git: bool, about: Option<ItemKey>, links: Vec<ItemKey>| {
        let workplace = if in_git {
            Workplace::Worktree {
                clone: setup.clone.clone(),
                request: WorktreeRequest {
                    connection: "forge".into(),
                    repository: "acme/widget".into(),
                    at: WorktreeAt::Clone,
                },
            }
        } else {
            Workplace::Folder(setup.dir.0.clone())
        };
        let options = StartOptions {
            about: about.map(SessionAbout::Item),
            links,
            ..StartOptions::default()
        };
        block_on(engine.start_session("fake".into(), workplace, options)).unwrap()
    };

    let from_nothing = start(true, None, Vec::new());
    assert_eq!(home(&engine, from_nothing), widget, "the repository chosen");
    let about = start(false, Some(item("acme/widget")), Vec::new());
    assert_eq!(home(&engine, about), widget, "its item's");
    let of_ticket = start(true, Some(ticket), Vec::new());
    assert_eq!(home(&engine, of_ticket), widget, "a ticket is in no repository");
    let nowhere = start(false, None, Vec::new());
    assert_eq!(home(&engine, nowhere), None, "none");
    let several = start(false, None, vec![item("acme/widget"), item("acme/gadget")]);
    assert_eq!(home(&engine, several), None, "several");
    let away = start(true, Some(item("acme/gadget")), Vec::new());
    assert_eq!(home(&engine, away), None, "its item's is not the one it works in");

    block_on(engine.link_item(from_nothing, item("acme/gadget"))).unwrap();
    assert_eq!(home(&engine, from_nothing), widget, "linked since");
    block_on(engine.dismiss_link(several, item("acme/gadget"))).unwrap();
    assert_eq!(home(&engine, several), None, "unlinked since");
}

/// A draft of a session in a new worktree of `acme/widget`, which is not cloned.
fn draft_to_clone(agent: &str) -> SessionDraft {
    SessionDraft {
        agent: agent.into(),
        workplace: Workplace::ToClone {
            request: WorktreeRequest {
                connection: "forge".into(),
                repository: "acme/widget".into(),
                at: WorktreeAt::DefaultBranch,
            },
        },
        options: StartOptions::default(),
        before: StartSteps::default(),
    }
}

/// What the steps are, by name.
fn named(steps: &StartSteps) -> Vec<&'static str> {
    steps
        .iter()
        .map(|step| match step.action {
            StartAction::Look { .. } => "look",
            StartAction::Clone { .. } => "clone",
            StartAction::Read { .. } => "read",
            StartAction::Worktree { .. } => "worktree",
            StartAction::Agent => "agent",
        })
        .collect()
}

fn all_done(steps: &StartSteps) -> bool {
    steps
        .iter()
        .all(|step| matches!(step.progress, StepProgress::Done { .. }))
}

/// A session in a repository without a clone clones it first; what its start does is known from the
/// first moment, and kept with the session. With a clone there already, cloning it is no step.
#[test]
fn a_start_clones_its_repository_first_and_says_its_steps() {
    let setup = Setup::new();
    std::fs::create_dir_all(setup.code()).unwrap();
    let engine = setup.engine();
    let message = || FirstMessage {
        text: "hello".into(),
        ..FirstMessage::default()
    };
    let draft = draft_to_clone("fake");
    let to_come = engine.start_steps(&draft, &message());
    assert_eq!(named(&to_come), ["clone", "worktree", "agent"]);
    assert!(to_come.iter().all(|step| step.progress == StepProgress::ToCome));

    let starting = engine.start_with_message(draft, message());
    let progress = starting.steps();
    assert_eq!(named(&progress.now()), ["clone", "worktree", "agent"]);
    let (key, turn) = block_on(starting).unwrap().keep();
    block_on(turn).unwrap();
    let steps = progress.now();
    assert_eq!(named(&steps), ["clone", "worktree", "agent"]);
    assert!(all_done(&steps), "{steps:?}");
    let transcript = block_on(engine.session(key)).unwrap().unwrap();
    assert_eq!(transcript.start, Some(steps), "kept with the session");
    let worktree = block_on(engine.worktree(key)).unwrap().unwrap();
    assert!(worktree.created);
    assert_eq!(worktree.clone, setup.code().join("forge/acme/widget"));

    let again = engine.start_with_message(draft_to_clone("fake"), message());
    let progress = again.steps();
    let (_, turn) = block_on(again).unwrap().keep();
    block_on(turn).unwrap();
    let steps = progress.now();
    assert_eq!(named(&steps), ["worktree", "agent"], "a clone is there");
    assert!(all_done(&steps), "{steps:?}");
}

/// A repository that cannot be cloned fails the start at that step: nothing after it, nothing made.
#[test]
fn a_start_that_cannot_clone_fails_at_that_step() {
    let setup = Setup::new();
    std::fs::create_dir_all(setup.code()).unwrap();
    let engine = setup.engine();
    let mut draft = draft_to_clone("fake");
    if let Workplace::ToClone { request } = &mut draft.workplace {
        request.repository = "acme/missing".into();
    }
    let starting = engine.start_with_message(draft, FirstMessage::default());
    let progress = starting.steps();
    let Err(crate::Error::Unsent(unsent)) = block_on(starting) else {
        panic!("the session started");
    };
    assert!(matches!(unsent.error, crate::Error::Git(_)), "{}", unsent.error);
    let steps = progress.now();
    assert_eq!(named(&steps), ["clone"], "none to come");
    assert!(matches!(steps.failed(), Some(StartAction::Clone { .. })));
    assert_eq!(block_on(engine.sessions()).unwrap(), Vec::new());
}

/// An agent that is not installed fails before anything is cloned for it.
#[test]
fn nothing_is_cloned_for_an_agent_that_cannot_start() {
    let setup = Setup::new();
    std::fs::create_dir_all(setup.code()).unwrap();
    let engine = setup.engine();
    let starting = engine.start_with_message(draft_to_clone("missing"), FirstMessage::default());
    let progress = starting.steps();
    assert!(block_on(starting).is_err());
    let steps = progress.now();
    assert_eq!(named(&steps), ["agent"]);
    assert_eq!(steps.failed(), Some(&StartAction::Agent));
    assert!(!setup.code().join("forge").exists(), "nothing cloned");
}

/// A session started by its first message in a worktree that cannot take it (an attachment that
/// cannot be read) leaves nothing: no worktree, no branch, no session; the message comes back.
#[test]
fn a_first_message_refused_in_a_worktree_leaves_no_worktree() {
    let setup = Setup::new();
    let engine = setup.engine();
    let draft = SessionDraft {
        agent: "fake".into(),
        workplace: Workplace::Worktree {
            clone: setup.clone.clone(),
            request: WorktreeRequest {
                connection: "forge".into(),
                repository: "acme/widget".into(),
                at: WorktreeAt::DefaultBranch,
            },
        },
        options: StartOptions::default(),
        before: StartSteps::default(),
    };
    let message = FirstMessage {
        text: "fix it".into(),
        attachments: vec![Attachment::File {
            path: setup.dir.0.join("no-such-file.txt"),
        }],
        items: Vec::new(),
        review: None,
    };
    let Err(crate::Error::Unsent(unsent)) = block_on(engine.start_with_message(draft, message.clone())) else {
        panic!("the first message went");
    };
    assert_eq!(unsent.message, message, "given back");
    assert!(matches!(unsent.error, crate::Error::Attachment(_)));
    assert_eq!(block_on(engine.sessions()).unwrap(), Vec::new());
    let worktrees = setup.root().join("worktrees");
    assert_eq!(
        std::fs::read_dir(&worktrees).map_or(0, Iterator::count),
        0,
        "its worktree removed"
    );
    assert_eq!(
        setup.git(&setup.clone, &["branch", "--list", "gargouille/*"]),
        "",
        "its branch removed"
    );
}

/// A repository's path is joined a part at a time: shown with the platform's separator only
/// (Windows' `\`), never `acme/widget` whole under a Windows path.
#[test]
fn a_repository_path_is_joined_with_the_platform_s_separator() {
    let base = std::path::Path::new("root");
    let under = crate::git::repository_under(base, "acme/team/widget");
    assert_eq!(
        under.display().to_string(),
        base.join("acme").join("team").join("widget").display().to_string()
    );
}

/// The clones are matched to the connections there are: kept in memory, never for others (#1073).
#[test]
fn the_clones_are_matched_again_when_the_connections_change() {
    let setup = Setup::new();
    let origin = format!("{}acme/widget.git", setup.forge.base_url);
    setup.user_repository("widget", &[("origin", &origin)]);
    let engine = setup.engine_with("version = 1\n", Arc::new(ForgeTokens), None);
    let matched = || {
        let clones = block_on(engine.local_clones(false)).unwrap();
        let repositories = clones.into_iter().flat_map(|clone| clone.repositories);
        repositories.map(|found| found.connection).collect::<Vec<_>>()
    };
    assert_eq!(matched(), Vec::<String>::new());

    let forge = "version = 1\n\n[[connection]]\nid = \"forge\"\nkind = \"forge\"\nurl = \"https://forge.test\"\n";
    block_on(engine.set_sources(SourcesConfig::parse(forge).unwrap())).unwrap();
    assert_eq!(matched(), ["forge"]);

    block_on(engine.set_sources(SourcesConfig::default())).unwrap();
    assert_eq!(matched(), Vec::<String>::new());
}
