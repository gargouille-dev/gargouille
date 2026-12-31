//! Gargouille's git against real repositories in a temporary directory: a bare repository as the
//! forge (a `file://` URL), never the network. The user's git configuration is kept out (a
//! scratch `HOME` and global configuration, no system one).

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use futures::future::BoxFuture;
use gargouille_model::agent::{SessionKey, SnapshotPoint};
use gargouille_sandbox::{Exit, Process, Running};
use gargouille_source::GitAccess;

use super::process::{Credentials, Git, Run, Runs};
use super::{repo, snapshot};
use crate::tests::TempDir;

const TOKEN: &str = "gargouille-test-token-5f3a";

/// Runs `future` on a runtime of its own: git runs as tokio processes.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// A scratch git setup in a temporary directory: its configuration, and what runs git there.
pub(crate) struct Scratch {
    pub(crate) dir: TempDir,
}

impl Scratch {
    pub(crate) fn new() -> Self {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.0.join("home")).unwrap();
        std::fs::write(
            dir.0.join("gitconfig"),
            "[init]\n\tdefaultBranch = main\n[user]\n\tname = Test\n\temail = test@example.com\n\
             [protocol \"file\"]\n\tallow = always\n[advice]\n\tdetachedHead = false\n",
        )
        .unwrap();
        Self { dir }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    /// The environment that keeps the user's git configuration out.
    pub(crate) fn environment(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".into(), self.path("home").display().to_string()),
            ("GIT_CONFIG_GLOBAL".into(), self.path("gitconfig").display().to_string()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ]
    }

    pub(crate) fn git(&self) -> Git {
        Git::new(None, self.environment(), self.path("no-hooks"))
    }

    /// Runs git in `dir` for the test's own setup; its output.
    pub(crate) fn run(&self, dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .envs(self.environment())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// A forge: bare repository `acme/widget` with `main` (one commit) and pull request 7's head
    /// (a commit on top), under `remote/`; its `file://` base URL.
    pub(crate) fn forge(&self) -> String {
        let seed = self.path("seed");
        std::fs::create_dir_all(&seed).unwrap();
        self.run(&seed, &["init", "-q"]);
        std::fs::write(seed.join("README.md"), "widget\n").unwrap();
        std::fs::write(seed.join(".gitignore"), "*.log\n").unwrap();
        self.run(&seed, &["add", "-A"]);
        self.run(&seed, &["commit", "-qm", "first"]);
        let bare = self.path("remote/acme/widget.git");
        std::fs::create_dir_all(&bare).unwrap();
        self.run(&bare, &["init", "-q", "--bare"]);
        self.run(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
        std::fs::write(seed.join("fix.txt"), "the fix\n").unwrap();
        self.run(&seed, &["add", "-A"]);
        self.run(&seed, &["commit", "-qm", "the fix"]);
        self.run(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/pull/7/head"]);
        file_url(&self.path("remote"))
    }

    /// The user's clone of the forge's `acme/widget`.
    pub(crate) fn clone_of(&self, base: &str) -> PathBuf {
        let clone = self.path("clone");
        self.run(
            &self.dir.0,
            &["clone", "-q", &format!("{base}acme/widget.git"), "clone"],
        );
        clone
    }
}

/// `dir` as a `file://` URL ending with `/`.
pub(crate) fn file_url(dir: &Path) -> String {
    let path = dir.display().to_string().replace('\\', "/");
    if path.starts_with('/') {
        format!("file://{path}/")
    } else {
        format!("file:///{path}/")
    }
}

fn access(base: &str) -> GitAccess {
    GitAccess {
        base_url: base.to_owned(),
        username: "x-access-token",
        change_refs: "refs/pull",
    }
}

/// Every file under `dir` holding `needle`.
pub(crate) fn files_holding(dir: &Path, needle: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_holding(&path, needle));
        } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(needle.len()).any(|window| window == needle)) {
            found.push(path);
        }
    }
    found
}

/// The token goes to git in its environment only, as an HTTP header scoped to the forge, with
/// terminal prompts off; never in an argument. Without credentials, nothing of the kind.
#[test]
fn a_token_reaches_git_only_in_its_environment_scoped_to_the_forge() {
    let scratch = Scratch::new();
    let git = scratch.git();
    let credentials = Credentials::new(
        &access("https://github.com/"),
        "https://github.com/acme/widget.git",
        TOKEN,
    );
    let dir = scratch.dir.0.clone();

    let command = git
        .command(&Run::new(&dir, ["fetch", "https://github.com/acme/widget.git"]).credentials(Some(&credentials)))
        .unwrap();
    let envs: BTreeMap<String, Option<String>> = command
        .as_std()
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let basic = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("x-access-token:{TOKEN}"),
    );
    assert_eq!(envs["GIT_CONFIG_COUNT"].as_deref(), Some("5"));
    // The header for the repository's URL only, as git matches it (ending with `/`).
    assert_eq!(
        envs["GIT_CONFIG_KEY_0"].as_deref(),
        Some("http.https://github.com/acme/widget.git/.extraHeader")
    );
    assert_eq!(
        envs["GIT_CONFIG_VALUE_0"].as_deref(),
        Some(format!("Authorization: Basic {basic}").as_str())
    );
    // No credential helper is asked (an empty value resets their list): none of the user's or
    // the repository's answers for another account.
    assert_eq!(envs["GIT_CONFIG_KEY_1"].as_deref(), Some("credential.helper"));
    assert_eq!(envs["GIT_CONFIG_VALUE_1"].as_deref(), Some(""));
    // No redirect is followed: after one, git would send the header to the new host. Set for
    // the URL the header goes to too, so that no configuration more specific overrides it.
    for (index, key) in [
        "http.followRedirects",
        "http.https://github.com/.followRedirects",
        "http.https://github.com/acme/widget.git/.followRedirects",
    ]
    .into_iter()
    .enumerate()
    {
        let index = index + 2;
        assert_eq!(envs[&format!("GIT_CONFIG_KEY_{index}")].as_deref(), Some(key));
        assert_eq!(envs[&format!("GIT_CONFIG_VALUE_{index}")].as_deref(), Some("false"));
    }
    // A `git -c` of Gargouille's environment, read after these, is not given on.
    assert_eq!(envs["GIT_CONFIG_PARAMETERS"], None);
    assert_eq!(envs["GIT_TERMINAL_PROMPT"].as_deref(), Some("0"));
    // Gargouille's own pointers to a repository are not given on.
    assert_eq!(envs["GIT_DIR"], None);
    let args: Vec<&OsStr> = command.as_std().get_args().collect();
    assert!(
        args.iter().all(|arg| {
            let arg = arg.to_string_lossy();
            !arg.contains(TOKEN) && !arg.contains(&basic)
        }),
        "{args:?}"
    );
    // Hooks off: nothing of the repository runs with the token in its environment.
    assert!(
        args.iter()
            .any(|arg| arg.to_string_lossy().starts_with("core.hooksPath="))
    );

    let without = git.command(&Run::new(&dir, ["status"])).unwrap();
    assert!(
        without
            .as_std()
            .get_envs()
            .all(|(name, _)| !name.to_string_lossy().starts_with("GIT_CONFIG_KEY"))
    );
    assert!(!format!("{credentials:?}").contains(TOKEN));
}

/// What git says is redacted before it is told: the token in no form appears in an error.
#[test]
fn what_git_says_is_redacted() {
    let scratch = Scratch::new();
    let git = scratch.git();
    let credentials = Credentials::new(
        &access("https://github.com/"),
        "https://github.com/acme/widget.git",
        TOKEN,
    );
    let dir = scratch.dir.0.clone();
    let missing = format!("{}{TOKEN}", file_url(&scratch.path("nowhere")));

    let error = block_on(git.output(Run::new(&dir, ["fetch", missing.as_str()]).credentials(Some(&credentials))))
        .unwrap_err()
        .to_string();
    assert!(!error.contains(TOKEN), "{error}");
    assert!(error.contains("{redacted}"), "{error}");
}

/// A snapshot holds the working tree's files, untracked ones too, ignored ones not, and touches
/// neither `HEAD`, the index, the working tree nor a branch. Nothing changed: no new snapshot.
/// Each has the previous one as its parent; diffs between them, from the base, to now.
#[test]
fn snapshots_hold_the_working_tree_and_touch_nothing() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let session = SessionKey(5);
    std::fs::write(clone.join("README.md"), "widget, changed\n").unwrap();
    std::fs::write(clone.join("new.txt"), "untracked\n").unwrap();
    std::fs::write(clone.join("debug.log"), "ignored\n").unwrap();
    scratch.run(&clone, &["add", "README.md"]);
    let head = scratch.run(&clone, &["rev-parse", "HEAD"]);
    let index = std::fs::read(clone.join(".git/index")).unwrap();
    let status = scratch.run(&clone, &["status", "--porcelain"]);
    let branches = scratch.run(&clone, &["for-each-ref", "refs/heads", "refs/remotes"]);

    let first = block_on(snapshot::take(&git, &clone, session)).unwrap().unwrap();

    assert_eq!(first.number, 1);
    assert_eq!(scratch.run(&clone, &["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read(clone.join(".git/index")).unwrap(), index);
    assert_eq!(scratch.run(&clone, &["status", "--porcelain"]), status);
    assert_eq!(
        scratch.run(&clone, &["for-each-ref", "refs/heads", "refs/remotes"]),
        branches
    );
    assert_eq!(scratch.run(&clone, &["rev-parse", "refs/gargouille/5/1"]), first.commit);
    assert_eq!(scratch.run(&clone, &["rev-parse", "refs/gargouille/5/1^"]), head);
    let files = scratch.run(&clone, &["ls-tree", "-r", "--name-only", "refs/gargouille/5/1"]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        [".gitignore", "README.md", "new.txt"]
    );
    assert_eq!(
        scratch.run(&clone, &["show", "refs/gargouille/5/1:README.md"]),
        "widget, changed"
    );

    // Nothing changed since: none.
    assert_eq!(block_on(snapshot::take(&git, &clone, session)).unwrap(), None);

    std::fs::write(clone.join("new.txt"), "untracked, changed\n").unwrap();
    let second = block_on(snapshot::take(&git, &clone, session)).unwrap().unwrap();
    assert_eq!(second.number, 2);
    assert_eq!(
        scratch.run(&clone, &["rev-parse", "refs/gargouille/5/2^"]),
        first.commit
    );
    let listed = block_on(snapshot::list(&git, &clone, session)).unwrap();
    assert_eq!(listed, [first.clone(), second.clone()]);
    // Another session's are its own.
    assert_eq!(
        block_on(snapshot::list(&git, &clone, SessionKey(6))).unwrap(),
        Vec::new()
    );

    let between = block_on(snapshot::diff(
        &git,
        &clone,
        session,
        SnapshotPoint::Snapshot(1),
        SnapshotPoint::Snapshot(2),
    ))
    .unwrap();
    assert!(between.contains("+untracked, changed"), "{between}");
    assert!(!between.contains("README.md"), "{between}");
    let from_base = block_on(snapshot::diff(
        &git,
        &clone,
        session,
        SnapshotPoint::Base,
        SnapshotPoint::Snapshot(1),
    ))
    .unwrap();
    assert!(
        from_base.contains("+widget, changed") && from_base.contains("new.txt"),
        "{from_base}"
    );
    std::fs::write(clone.join("later.txt"), "after the turn\n").unwrap();
    let since = block_on(snapshot::diff(
        &git,
        &clone,
        session,
        SnapshotPoint::Snapshot(2),
        SnapshotPoint::Now,
    ))
    .unwrap();
    assert!(
        since.contains("+after the turn") && !since.contains("debug.log"),
        "{since}"
    );
    assert!(
        block_on(snapshot::diff(
            &git,
            &clone,
            session,
            SnapshotPoint::Snapshot(9),
            SnapshotPoint::Now
        ))
        .is_err()
    );
    // Still untouched.
    assert_eq!(std::fs::read(clone.join(".git/index")).unwrap(), index);
}

/// A repository without a commit yet is snapshotted too: the first snapshot has no parent.
#[test]
fn a_repository_without_a_commit_is_snapshotted() {
    let scratch = Scratch::new();
    let dir = scratch.path("empty");
    std::fs::create_dir_all(&dir).unwrap();
    scratch.run(&dir, &["init", "-q"]);
    let git = scratch.git();
    assert_eq!(block_on(snapshot::take(&git, &dir, SessionKey(1))).unwrap(), None);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    let first = block_on(snapshot::take(&git, &dir, SessionKey(1))).unwrap().unwrap();
    assert_eq!(first.number, 1);
    let diff = block_on(snapshot::diff(
        &git,
        &dir,
        SessionKey(1),
        SnapshotPoint::Base,
        SnapshotPoint::Snapshot(1),
    ))
    .unwrap();
    assert!(diff.contains("+a"), "{diff}");
}

/// A worktree at a pull request's head: its ref fetched into a local one, the worktree on a new
/// branch there. Removed with its branch; never the clone, nor anything outside the root.
#[test]
fn a_worktree_is_added_at_a_fetched_ref_and_removed_only_under_the_root() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let url = format!("{base}acme/widget.git");
    let root = scratch.path("worktrees");
    let path = root.join("w1");
    let pull = scratch.run(
        &scratch.path("remote/acme/widget.git"),
        &["rev-parse", "refs/pull/7/head"],
    );

    assert_eq!(
        block_on(repo::default_branch(&git, &clone, &url, None)).unwrap(),
        "refs/heads/main"
    );
    block_on(repo::fetch(
        &git,
        &clone,
        &url,
        "refs/pull/7/head",
        "refs/gargouille/fetch/w1",
        None,
    ))
    .unwrap();
    block_on(repo::add_worktree(
        &git,
        &clone,
        &path,
        "gargouille/w1",
        "refs/gargouille/fetch/w1",
    ))
    .unwrap();

    assert_eq!(scratch.run(&path, &["rev-parse", "HEAD"]), pull);
    assert_eq!(scratch.run(&path, &["branch", "--show-current"]), "gargouille/w1");
    assert_eq!(top(&git, &path), std::fs::canonicalize(&path).unwrap());
    // The clone's own checkout is untouched.
    assert_eq!(scratch.run(&clone, &["branch", "--show-current"]), "main");

    // Never the clone, nor a path outside the root.
    assert!(block_on(repo::remove_worktree(&git, &root, &clone, &clone, None)).is_err());
    assert!(
        block_on(repo::remove_worktree(
            &git,
            &scratch.path("elsewhere"),
            &clone,
            &path,
            None
        ))
        .is_err()
    );
    assert!(path.exists() && clone.join("README.md").exists());

    std::fs::write(path.join("work.txt"), "unsaved work\n").unwrap();
    block_on(repo::remove_worktree(&git, &root, &clone, &path, Some("gargouille/w1"))).unwrap();
    assert!(!path.exists());
    assert!(clone.join("README.md").exists());
    assert_eq!(scratch.run(&clone, &["branch", "--list", "gargouille/w1"]), "");
    assert_eq!(
        scratch
            .run(&clone, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
}

fn top(git: &Git, dir: &Path) -> PathBuf {
    std::fs::canonicalize(block_on(repo::top_level(git, dir)).unwrap()).unwrap()
}

/// After a fetch, a worktree, a push and a clone with a token, it is nowhere on disk: not in a
/// remote URL, the configuration, a credential store, the forge.
#[test]
fn the_token_is_never_written_to_disk() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let url = format!("{base}acme/widget.git");
    let credentials = Credentials::new(&access(&base), &url, TOKEN);
    let path = scratch.path("worktrees/w1");

    block_on(repo::fetch(
        &git,
        &clone,
        &url,
        "refs/pull/7/head",
        "refs/gargouille/fetch/w1",
        Some(&credentials),
    ))
    .unwrap();
    block_on(repo::add_worktree(
        &git,
        &clone,
        &path,
        "gargouille/w1",
        "refs/gargouille/fetch/w1",
    ))
    .unwrap();
    block_on(repo::push(
        &git,
        &path,
        "HEAD",
        &url,
        "fix-from-gargouille",
        Some(&credentials),
    ))
    .unwrap();
    block_on(repo::clone(
        &git,
        &url,
        &scratch.path("clones/acme/widget"),
        Some(&credentials),
    ))
    .unwrap();

    let basic = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("x-access-token:{TOKEN}"),
    );
    for needle in [TOKEN, basic.as_str()] {
        assert_eq!(files_holding(&scratch.dir.0, needle.as_bytes()), Vec::<PathBuf>::new());
    }
    assert_eq!(
        scratch.run(
            &scratch.path("remote/acme/widget.git"),
            &["rev-parse", "refs/heads/fix-from-gargouille"]
        ),
        scratch.run(&path, &["rev-parse", "HEAD"])
    );
    let config = scratch.run(&clone, &["config", "--list", "--show-origin"]);
    assert!(!config.contains(TOKEN) && !config.contains("extraheader"), "{config}");
}

/// A push is never forced: a branch that moved elsewhere is refused.
#[test]
fn a_push_is_never_forced() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let url = format!("{base}acme/widget.git");
    // The forge's `main` has the first commit; the pull request's head is not on it: a push of
    // an older commit onto the pull request's ref is not a fast-forward.
    block_on(repo::push(&git, &clone, "HEAD", &url, "main", None)).unwrap();
    scratch.run(&clone, &["checkout", "-q", "--detach", "HEAD"]);
    std::fs::write(clone.join("other.txt"), "other\n").unwrap();
    scratch.run(&clone, &["add", "-A"]);
    scratch.run(&clone, &["commit", "-qm", "other"]);
    scratch.run(&clone, &["push", "-q", "origin", "HEAD:refs/heads/moved"]);
    scratch.run(&clone, &["reset", "-q", "--hard", "HEAD^"]);
    assert!(block_on(repo::push(&git, &clone, "HEAD", &url, "moved", None)).is_err());
    assert!(!block_on(repo::valid_branch(&git, &clone, "bad..name")).unwrap());
    assert!(!block_on(repo::valid_branch(&git, &clone, "-x")).unwrap());
    assert!(!block_on(repo::valid_branch(&git, &clone, "@{-1}")).unwrap());
    assert!(block_on(repo::valid_branch(&git, &clone, "fix/cache")).unwrap());
}

/// What git is given, as the process sees it: a wrapper standing for git writes its environment
/// down, then runs git. The token is there for the fetch only, as the header.
#[cfg(unix)]
#[test]
fn the_process_receives_the_token_as_a_header_only_when_it_talks_to_the_forge() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let log = scratch.path("git-env.log");
    let wrapper = scratch.path("fake-git");
    let real = gargouille_platform::find_program("git").unwrap();
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\n{{ echo \"--- $*\"; env; }} >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = Git::new(Some(wrapper), scratch.environment(), scratch.path("no-hooks"));
    let url = format!("{base}acme/widget.git");
    let credentials = Credentials::new(&access(&base), &url, TOKEN);

    block_on(repo::fetch(
        &git,
        &clone,
        &url,
        "refs/pull/7/head",
        "refs/gargouille/fetch/w",
        Some(&credentials),
    ))
    .unwrap();
    assert!(block_on(repo::valid_branch(&git, &clone, "fix/cache")).unwrap());

    let logged = std::fs::read_to_string(&log).unwrap();
    let mut runs = logged.split("--- ").filter(|run| !run.is_empty());
    let fetch = runs.next().unwrap();
    let basic = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("x-access-token:{TOKEN}"),
    );
    assert!(fetch.starts_with("-c core.hooksPath="), "{fetch}");
    assert!(fetch.contains("\nGIT_CONFIG_COUNT=5\n"), "{fetch}");
    assert!(fetch.contains("\nGIT_CONFIG_KEY_2=http.followRedirects\n"), "{fetch}");
    assert!(
        fetch.contains(&format!("\nGIT_CONFIG_KEY_4=http.{url}/.followRedirects\n")),
        "{fetch}"
    );
    assert!(fetch.contains("\nGIT_CONFIG_VALUE_4=false\n"), "{fetch}");
    assert!(fetch.contains("\nGIT_CONFIG_KEY_1=credential.helper\n"), "{fetch}");
    assert!(fetch.contains("\nGIT_CONFIG_VALUE_1=\n"), "{fetch}");
    assert!(
        fetch.contains(&format!("\nGIT_CONFIG_KEY_0=http.{url}/.extraHeader\n")),
        "{fetch}"
    );
    assert!(
        fetch.contains(&format!("\nGIT_CONFIG_VALUE_0=Authorization: Basic {basic}\n")),
        "{fetch}"
    );
    assert!(fetch.contains("\nGIT_TERMINAL_PROMPT=0\n"), "{fetch}");
    assert!(!fetch.lines().next().unwrap().contains(TOKEN));
    let local = runs.next().unwrap();
    assert!(
        !local.contains(TOKEN) && !local.contains(&basic) && !local.contains("GIT_CONFIG_KEY_0"),
        "{local}"
    );
}

/// A worktree path leaving the root, by `..` or through a symbolic link, is refused: neither the
/// clone nor a worktree elsewhere is removed. One under the root is.
#[test]
fn a_worktree_outside_the_root_is_never_removed() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let root = scratch.path("worktrees");
    std::fs::create_dir_all(&root).unwrap();
    let elsewhere = scratch.path("elsewhere/w2");
    block_on(repo::add_worktree(&git, &clone, &elsewhere, "gargouille/w2", "HEAD")).unwrap();

    // Up and out of the root.
    let up = root.join("..").join("elsewhere").join("w2");
    assert!(block_on(repo::remove_worktree(&git, &root, &clone, &up, Some("gargouille/w2"))).is_err());
    let to_clone = root.join("..").join("clone");
    assert!(block_on(repo::remove_worktree(&git, &root, &clone, &to_clone, None)).is_err());
    assert!(elsewhere.join("README.md").exists() && clone.join("README.md").exists());
    assert_eq!(
        scratch.run(
            &clone,
            &["branch", "--list", "--format=%(refname:short)", "gargouille/w2"]
        ),
        "gargouille/w2"
    );

    // Through a link out of the root.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(scratch.path("elsewhere"), root.join("link")).unwrap();
        let linked = root.join("link").join("w2");
        assert!(
            block_on(repo::remove_worktree(
                &git,
                &root,
                &clone,
                &linked,
                Some("gargouille/w2")
            ))
            .is_err()
        );
        assert!(elsewhere.join("README.md").exists());
        let to_clone = root.join("link").join("..").join("clone");
        assert!(block_on(repo::remove_worktree(&git, &root, &clone, &to_clone, None)).is_err());
        assert!(clone.join("README.md").exists());
    }

    // One under the root: removed.
    let path = root.join("w1");
    block_on(repo::add_worktree(&git, &clone, &path, "gargouille/w1", "HEAD")).unwrap();
    block_on(repo::remove_worktree(&git, &root, &clone, &path, Some("gargouille/w1"))).unwrap();
    assert!(!path.exists());
    assert_eq!(scratch.run(&clone, &["branch", "--list", "gargouille/w1"]), "");
}

/// The agent renamed the worktree's branch: removing it still completes, without an error.
#[test]
fn a_worktree_whose_branch_is_gone_is_removed() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let root = scratch.path("worktrees");
    let path = root.join("w1");
    block_on(repo::add_worktree(&git, &clone, &path, "gargouille/w1", "HEAD")).unwrap();
    scratch.run(&path, &["branch", "-m", "gargouille/w1", "renamed"]);

    block_on(repo::remove_worktree(&git, &root, &clone, &path, Some("gargouille/w1"))).unwrap();
    assert!(!path.exists());
    // What the agent named its branch is its own: left.
    assert_eq!(
        scratch.run(&clone, &["branch", "--list", "--format=%(refname:short)", "renamed"]),
        "renamed"
    );
    // Gone already, worktree and branch: nothing to do, no error.
    block_on(repo::remove_worktree(&git, &root, &clone, &path, Some("gargouille/w1"))).unwrap();
}

/// A git that answers more than its limit, then goes on without writing: ended at once, the call
/// failing within a bound, the process gone.
#[cfg(unix)]
#[test]
fn a_git_answering_too_much_is_ended_at_once() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = Scratch::new();
    let pid = scratch.path("fake-git.pid");
    let fake = scratch.path("talkative-git");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nhead -c 200000 /dev/zero\nexec sleep 30\n",
            pid.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = Git::new(Some(fake), scratch.environment(), scratch.path("no-hooks"));
    let dir = scratch.dir.0.clone();

    let started = std::time::Instant::now();
    let outcome = block_on(git.bytes(Run::new(&dir, ["diff"]).limit(1000)));
    let took = started.elapsed();
    let error = outcome.unwrap_err();
    assert!(
        matches!(error, crate::Error::GitTooLarge { limit: 1000, .. }),
        "told apart from git failing: {error}"
    );
    let error = error.to_string();
    assert!(error.contains("more than 1000 bytes"), "{error}");
    assert!(took < std::time::Duration::from_secs(10), "took {took:?}");
    let pid = std::fs::read_to_string(&pid).unwrap();
    let pid = pid.trim();
    // Killed, it may still be to be reaped: it then has no command line any more.
    let runs = || std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| !line.is_empty());
    while runs() && started.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!runs(), "git {pid} still runs");
}

/// A git that says more than it is asked for, and ends only when it is dropped.
struct Endless;

impl Runs for Endless {
    fn start<'a>(&'a self, _run: &'a Run<'_>) -> BoxFuture<'a, crate::Result<Process>> {
        Box::pin(async {
            Ok(Process {
                stdin: Box::new(tokio::io::sink()),
                stdout: Box::new(tokio::io::repeat(b'x')),
                stderr: Box::new(tokio::io::empty()),
                running: Box::new(Self),
            })
        })
    }
}

impl Running for Endless {
    fn ended(&mut self) -> BoxFuture<'_, gargouille_sandbox::Result<Exit>> {
        Box::pin(std::future::pending())
    }

    fn stop(self: Box<Self>) -> BoxFuture<'static, gargouille_sandbox::Result<()>> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn a_git_that_says_too_much_is_not_waited_for() {
    let answered = Endless.bytes(Run::new(Path::new("."), ["log"]).limit(1000));
    let answered = tokio::time::timeout(std::time::Duration::from_secs(5), answered).await;
    let error = answered.expect("it is not waited for").unwrap_err();
    assert!(
        matches!(error, crate::Error::GitTooLarge { limit: 1000, .. }),
        "{error}"
    );
}

/// A request a [`Forge`] received: its path, and its `Authorization` header if any.
type Received = (String, Option<String>);

/// A forge over HTTP on the loopback, for tests: git's "dumb" protocol, the files of `root` as they
/// are, or a redirect of every request to `redirect` (the same path on another base URL). Every
/// request is written down. Never the network: it listens on `127.0.0.1` only.
struct Forge {
    port: u16,
    received: std::sync::Arc<std::sync::Mutex<Vec<Received>>>,
}

impl Forge {
    fn serving(root: PathBuf) -> Self {
        Self::start(root, None)
    }

    fn redirecting(to: String) -> Self {
        Self::start(PathBuf::new(), Some(to))
    }

    fn start(root: PathBuf, redirect: Option<String>) -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = std::sync::Arc::default();
        let log = std::sync::Arc::clone(&received);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                Self::answer(&stream, &root, redirect.as_deref(), &log);
            }
        });
        Self { port, received }
    }

    /// Answers one request on `stream`, then closes it.
    fn answer(
        stream: &std::net::TcpStream,
        root: &Path,
        redirect: Option<&str>,
        log: &std::sync::Mutex<Vec<Received>>,
    ) {
        use std::io::{BufRead as _, Write as _};

        let mut reader = std::io::BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
        let mut authorization = None;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("authorization")
            {
                authorization = Some(value.trim().to_owned());
            }
        }
        log.lock().unwrap().push((path.clone(), authorization));
        let file = root.join(path.split('?').next().unwrap_or("").trim_start_matches('/'));
        let (status, extra, body) = match redirect {
            Some(to) => (
                "302 Found",
                format!("Location: {to}{}\r\n", path.trim_start_matches('/')),
                Vec::new(),
            ),
            None => match std::fs::read(&file) {
                Ok(body) if file.is_file() => ("200 OK", String::new(), body),
                _ => ("404 Not Found", String::new(), Vec::new()),
            },
        };
        let mut stream = stream;
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\n{extra}Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(&body);
    }

    /// Its base URL, on `host`.
    fn base(&self, host: &str) -> String {
        format!("http://{host}:{}/", self.port)
    }

    fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

/// The scratch forge's `acme/widget`, ready to be served over git's dumb HTTP protocol.
fn served_forge(scratch: &Scratch) -> PathBuf {
    scratch.forge();
    scratch.run(&scratch.path("remote/acme/widget.git"), &["update-server-info"]);
    scratch.path("remote")
}

/// Without a redirect, git sends the token's header to the forge, and the clone works.
#[test]
fn the_forge_receives_the_token_as_a_header() {
    let scratch = Scratch::new();
    let forge = Forge::serving(served_forge(&scratch));
    let git = scratch.git();
    let base = forge.base("127.0.0.1");
    let url = format!("{base}acme/widget.git");
    let credentials = Credentials::new(&access(&base), &url, TOKEN);

    block_on(repo::clone(
        &git,
        &url,
        &scratch.path("clones/acme/widget"),
        Some(&credentials),
    ))
    .unwrap();

    let basic = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("x-access-token:{TOKEN}"),
    );
    let received = forge.received();
    assert_ne!(received.len(), 0);
    assert!(
        received
            .iter()
            .all(|(_, authorization)| authorization.as_deref() == Some(format!("Basic {basic}").as_str())),
        "{received:?}"
    );
}

/// A forge redirecting git to another host (another name, another port): the token's header never
/// reaches it, neither on the redirected request nor on the ones git would make after it, from
/// the new base URL. Git does not follow it: the clone and the fetch fail, saying nothing of the
/// token.
#[test]
fn a_token_never_follows_a_redirect_to_another_host() {
    redirected_with_config(|_, _| String::new());
}

/// The user's configuration asking git to follow redirects for the forge, or for the repository
/// (git takes the setting of the most specific URL first, whatever the file): the token's header
/// still never reaches another host.
#[test]
fn no_configuration_lets_a_token_follow_a_redirect() {
    redirected_with_config(|base, _| format!("[http \"{base}\"]\n\tfollowRedirects = true\n"));
    redirected_with_config(|_, url| format!("[http \"{url}\"]\n\tfollowRedirects = true\n"));
    redirected_with_config(|_, url| format!("[http \"{url}/\"]\n\tfollowRedirects = true\n"));
    redirected_with_config(|base, _| {
        let host = base.trim_end_matches('/').replace("127.0.0.1", "*.0.0.1");
        format!("[http \"{host}\"]\n\tfollowRedirects = true\n")
    });
}

/// A clone and a fetch of a forge redirecting to another host, with `config(base URL, repository
/// URL)` in the user's git configuration and the clone's: the other host never gets the token.
fn redirected_with_config(config: impl Fn(&str, &str) -> String) {
    let scratch = Scratch::new();
    let elsewhere = Forge::serving(served_forge(&scratch));
    let forge = Forge::redirecting(elsewhere.base("localhost"));
    let git = scratch.git();
    let base = forge.base("127.0.0.1");
    let url = format!("{base}acme/widget.git");
    let credentials = Credentials::new(&access(&base), &url, TOKEN);
    let clone = scratch.clone_of(&file_url(&scratch.path("remote")));
    let config = config(&base, &url);
    let global = scratch.path("gitconfig");
    let user = std::fs::read_to_string(&global).unwrap();
    std::fs::write(&global, format!("{user}{config}")).unwrap();
    let local = clone.join(".git/config");
    let repository = std::fs::read_to_string(&local).unwrap();
    std::fs::write(&local, format!("{repository}{config}")).unwrap();

    let cloned = block_on(repo::clone(
        &git,
        &url,
        &scratch.path("clones/acme/widget"),
        Some(&credentials),
    ));
    let fetched = block_on(repo::fetch(
        &git,
        &clone,
        &url,
        "refs/pull/7/head",
        "refs/gargouille/fetch/w",
        Some(&credentials),
    ));

    let elsewhere = elsewhere.received();
    assert!(
        elsewhere.iter().all(|(_, authorization)| authorization.is_none()),
        "with {config:?}, the other host received the token: {:?}",
        elsewhere.iter().map(|(path, _)| path).collect::<Vec<_>>()
    );
    assert_ne!(forge.received().len(), 0);
    for result in [cloned, fetched] {
        let error = result.unwrap_err().to_string();
        assert!(!error.contains(TOKEN), "{error}");
    }
}

/// What a worktree would lose: tracked files changed (staged or not, deleted), untracked files
/// (each, in folders too; ignored ones not), and commits on no remote-tracking branch nor under
/// the refs known to be saved (where the session started, what Gargouille pushed).
#[test]
fn unsaved_work_counts_changes_untracked_files_and_commits_on_no_remote() {
    let scratch = Scratch::new();
    let base = scratch.forge();
    let clone = scratch.clone_of(&base);
    let git = scratch.git();
    let saved = |known: &[String]| block_on(repo::unsaved(&git, &clone, known)).unwrap();

    assert!(saved(&[]).is_empty(), "a fresh clone loses nothing");

    std::fs::write(clone.join("README.md"), "widget, changed\n").unwrap();
    std::fs::write(clone.join(".gitignore"), "*.log\nmore\n").unwrap();
    scratch.run(&clone, &["add", ".gitignore"]);
    std::fs::write(clone.join("debug.log"), "ignored\n").unwrap();
    std::fs::create_dir_all(clone.join("notes/deep")).unwrap();
    std::fs::write(clone.join("notes/a.txt"), "a\n").unwrap();
    std::fs::write(clone.join("notes/deep/b.txt"), "b\n").unwrap();
    let work = saved(&[]);
    assert_eq!((work.changed, work.untracked, work.unpushed), (2, 2, 0));

    scratch.run(&clone, &["add", "-A"]);
    scratch.run(&clone, &["commit", "-qm", "one"]);
    std::fs::write(clone.join("two.txt"), "two\n").unwrap();
    scratch.run(&clone, &["add", "-A"]);
    scratch.run(&clone, &["commit", "-qm", "two"]);
    let work = saved(&[]);
    assert_eq!((work.changed, work.untracked, work.unpushed), (0, 0, 2));

    // Known saved: the first commit (where a session started), then both (pushed).
    scratch.run(&clone, &["update-ref", "refs/gargouille/5/base", "HEAD^"]);
    assert_eq!(saved(&["refs/gargouille/5/base".into()]).unpushed, 1);
    scratch.run(&clone, &["update-ref", "refs/gargouille/5/pushed", "HEAD"]);
    let known = ["refs/gargouille/5/base".into(), "refs/gargouille/5/pushed".into()];
    assert!(saved(&known).is_empty());
    // A ref not there (never pushed) is no error.
    assert_eq!(saved(&["refs/gargouille/6/pushed".into()]).unpushed, 2);

    // On a remote-tracking branch: saved.
    scratch.run(&clone, &["push", "-q", "origin", "HEAD:refs/heads/fix"]);
    scratch.run(&clone, &["fetch", "-q", "origin"]);
    assert!(saved(&[]).is_empty());
}

/// A repository without a commit: its files are untracked, no commit is unpushed.
#[test]
fn unsaved_work_before_the_first_commit() {
    let scratch = Scratch::new();
    let dir = scratch.path("empty");
    std::fs::create_dir_all(&dir).unwrap();
    scratch.run(&dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    let work = block_on(repo::unsaved(&scratch.git(), &dir, &[])).unwrap();
    assert_eq!((work.changed, work.untracked, work.unpushed), (0, 1, 0));
}

/// A worktree git cannot delete whole (read-only files and folders, as git's objects are, which
/// Windows refuses to delete) is deleted all the same.
#[test]
fn a_folder_with_read_only_files_and_folders_is_removed() {
    let scratch = Scratch::new();
    let dir = scratch.path("worktree");
    std::fs::create_dir_all(dir.join("objects/ab")).unwrap();
    let file = dir.join("objects/ab/cdef");
    std::fs::write(&file, "object").unwrap();
    for path in [file.as_path(), &dir.join("objects/ab"), &dir.join("objects")] {
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    block_on(repo::remove_dir(&dir)).unwrap();

    assert!(!dir.exists());
    // Already gone: nothing to do.
    block_on(repo::remove_dir(&dir)).unwrap();
}
