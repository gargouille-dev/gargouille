//! Sessions working in git in a sandbox with a disk of its own ([`Apart`]), through the engine: its
//! repository given, its work copied out, compared and pushed from here; a sandbox stopped, gone, or
//! lying; and no token in it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gargouille_model::agent::{PushOptions, SessionKey, SnapshotPoint, Worktree, WorktreeAt};
use gargouille_sandbox::SandboxProvider as _;

use super::apart::Apart;
use super::git::{Setup, TOKEN, WRITE_TOKEN, basic, said};
use crate::git::sandboxed::Limits;
use crate::git::tests::files_holding;
use crate::{Engine, Error, Result};

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    futures::executor::block_on(future)
}

/// A session at pull request 7, in a sandbox.
struct Session {
    setup: Setup,
    apart: Apart,
    engine: Engine,
    key: SessionKey,
    worktree: Worktree,
}

impl Session {
    fn new() -> Self {
        Self::at(WorktreeAt::Change(7))
    }

    fn at(at: WorktreeAt) -> Self {
        let (setup, apart) = (Setup::new(), Apart::new());
        let engine = setup.engine_in(Arc::new(apart.clone()));
        let key = setup.start(&engine, "fake", at).unwrap();
        let worktree = block_on(engine.worktree(key)).unwrap().unwrap();
        Self {
            setup,
            apart,
            engine,
            key,
            worktree,
        }
    }

    /// Git in its sandbox, as its agent would.
    fn inside(&self, args: &[&str]) -> String {
        self.setup.git(&self.worktree.path, args)
    }

    /// Git in the engine's copy.
    fn copy(&self, args: &[&str]) -> String {
        self.setup.git(&self.worktree.clone, args)
    }

    fn write(&self, file: &str, content: impl AsRef<[u8]>) {
        std::fs::write(self.worktree.path.join(file), content).unwrap();
    }

    /// Commits all there is in its sandbox: the commit.
    fn commit(&self, message: &str) -> String {
        self.inside(&["add", "-A"]);
        self.inside(&["commit", "-qm", message]);
        self.inside(&["rev-parse", "HEAD"])
    }

    /// The number of the snapshot taken now.
    fn snapshot(&self) -> Result<Option<u64>> {
        block_on(self.engine.snapshot(self.key)).map(|taken| taken.map(|snapshot| snapshot.number))
    }

    fn diff(&self, from: SnapshotPoint, to: SnapshotPoint) -> Result<String> {
        block_on(self.engine.snapshot_diff(self.key, from, to))
    }

    fn push(&self, branch: &str) -> Result<()> {
        let options = PushOptions {
            branch: branch.to_owned(),
            open_change: None,
        };
        block_on(self.engine.push(self.key, options)).map(drop)
    }

    /// The commit the forge has on `branch`.
    fn pushed(&self, branch: &str) -> String {
        let name = format!("refs/heads/{branch}");
        self.setup.git(&self.setup.bare(), &["rev-parse", &name])
    }

    fn stop(&self) {
        block_on(self.apart.stop(&self.apart.ids()[0])).unwrap();
    }

    fn destroy(&self) {
        block_on(self.apart.destroy(&self.apart.ids()[0])).unwrap();
    }

    /// The session's refs in the engine's copy, and what each is.
    fn refs(&self) -> String {
        self.copy(&["for-each-ref", "refs/gargouille/"])
    }

    /// What copying out comes to within `limits`.
    fn copied_within(&self, limits: Limits) -> Result<String> {
        let (key, copy) = (self.key, self.worktree.clone.clone());
        block_on(self.engine.spawn(move |shared| {
            Box::pin(async move {
                let sandboxed = shared.workspaces.sandboxed(key).unwrap();
                sandboxed.copy_out(&shared.git.git, &copy, key, limits).await
            })
        }))
    }
}

/// Every form a token of the forge could take.
fn secrets() -> [String; 4] {
    [
        TOKEN.to_owned(),
        WRITE_TOKEN.to_owned(),
        basic(TOKEN),
        basic(WRITE_TOKEN),
    ]
}

#[test]
fn a_session_starts_on_its_branch_in_a_sandbox_that_has_the_commits() {
    let session = Session::new();
    let worktree = &session.worktree;
    assert!(
        worktree.path.starts_with(session.apart.disk()),
        "it works in the sandbox"
    );
    assert!(
        worktree.path.ends_with("src/widget"),
        "not among what the agent keeps at home"
    );
    assert!(worktree.clone.starts_with(session.setup.root().join("copies")));
    let bare = session.setup.bare();
    let head = |name| session.setup.git(&bare, &["rev-parse", name]);
    assert_eq!(session.inside(&["rev-parse", "HEAD"]), head("refs/pull/7/head"));
    assert_eq!(
        Some(session.inside(&["branch", "--show-current"])),
        worktree.branch,
        "a branch of its own"
    );
    // What a clone would know: the default branch, and where the repository is.
    assert_eq!(session.inside(&["rev-parse", "origin/main"]), head("refs/heads/main"));
    assert_eq!(
        session.inside(&["remote", "get-url", "origin"]),
        format!("file://{}", bare.display())
    );
    assert_eq!(session.inside(&["status", "--porcelain"]), "");
    // The agent commits as the user.
    assert_eq!(session.inside(&["config", "--local", "user.email"]), "test@example.com");
    // The user's clone has no part in it.
    assert_eq!(
        session
            .setup
            .git(&session.setup.clone, &["for-each-ref", "refs/gargouille/"]),
        ""
    );
}

#[test]
fn what_the_agent_does_in_a_turn_is_snapshotted_here() {
    let session = Session::new();
    let start = session.inside(&["rev-parse", "HEAD"]);
    said(&session.engine, session.key, "run git commit -q --allow-empty -m first");
    said(&session.engine, session.key, "run touch new.txt");
    let snapshots = block_on(session.engine.snapshots(session.key)).unwrap();
    let numbers: Vec<u64> = snapshots.iter().map(|snapshot| snapshot.number).collect();
    assert_eq!(numbers, [1], "an empty commit changes no file");
    assert_eq!(
        session.copy(&["rev-parse", &format!("{}^", snapshots[0].commit)]),
        start
    );
    let files = session.copy(&["ls-tree", "--name-only", &snapshots[0].commit]);
    assert!(files.lines().any(|file| file == "new.txt"), "{files}");
}

#[test]
fn a_commit_and_what_is_not_committed_are_copied_out() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    let commit = session.commit("one");
    session.write("two.txt", "two\n");
    session.write("debug.log", "ignored\n");
    assert_eq!(session.snapshot().unwrap(), Some(1));
    // The commit itself is here, and the snapshot holds both.
    assert_eq!(session.copy(&["log", "-1", "--format=%s", &commit]), "one");
    let diff = session.diff(SnapshotPoint::Base, SnapshotPoint::Snapshot(1)).unwrap();
    assert!(diff.contains("+one") && diff.contains("+two"), "{diff}");
    assert!(!diff.contains("ignored"), "{diff}");
    // The agent's index is its own.
    assert_eq!(
        session.inside(&["status", "--porcelain"]),
        "?? two.txt",
        "it is left as it was"
    );
    session.write("three.txt", "three\n");
    let diff = session.diff(SnapshotPoint::Snapshot(1), SnapshotPoint::Now).unwrap();
    assert!(diff.contains("+three") && !diff.contains("two"), "{diff}");
}

/// How many packs crossed out of the sandboxes of `apart`.
fn packs(apart: &Apart) -> usize {
    let packs = |command: &&gargouille_sandbox::Command| command.args.iter().any(|arg| arg == "pack-objects");
    apart.ran().iter().filter(packs).count()
}

#[test]
fn nothing_crosses_when_nothing_is_new_and_only_what_is_new_otherwise() {
    let session = Session::new();
    let noise: Vec<u8> = (0..200_000_u32)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    session.write("noise.bin", noise);
    assert_eq!(session.snapshot().unwrap(), Some(1));
    assert_eq!(packs(&session.apart), 1);
    assert_eq!(session.snapshot().unwrap(), None);
    assert_eq!(packs(&session.apart), 1, "nothing is new");
    session.write("small.txt", "small\n");
    // The noise is not committed: it was copied all the same, and does not cross again.
    session
        .copied_within(Limits {
            bytes: 10_000,
            time: Duration::from_mins(1),
        })
        .unwrap();
    assert_eq!(packs(&session.apart), 2);
}

#[test]
fn a_branch_moved_backwards_and_its_commits_thrown_away_is_followed() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    let gone = session.commit("one");
    assert_eq!(session.snapshot().unwrap(), Some(1));
    session.inside(&["reset", "-q", "--hard", "HEAD~2"]);
    session.inside(&["reflog", "expire", "--expire=now", "--all"]);
    session.inside(&["gc", "-q", "--prune=now"]);
    session.write("other.txt", "other\n");
    let kept = session.commit("other");
    assert_eq!(session.snapshot().unwrap(), Some(2));
    let diff = session
        .diff(SnapshotPoint::Snapshot(1), SnapshotPoint::Snapshot(2))
        .unwrap();
    assert!(diff.contains("-one") && diff.contains("+other"), "{diff}");
    // The first snapshot is still whole, and what is pushed is where the branch is now.
    session.copy(&["fsck", "--strict", "--connectivity-only"]);
    session.push("moved").unwrap();
    assert_eq!(session.pushed("moved"), kept);
    assert_ne!(kept, gone);
}

#[test]
fn a_repository_made_anew_keeps_the_snapshots_there_were() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    assert_eq!(session.snapshot().unwrap(), Some(1));
    std::fs::remove_dir_all(session.worktree.path.join(".git")).unwrap();
    session.inside(&["init", "-q"]);
    session.write("two.txt", "two\n");
    // Before it has a commit, and after.
    assert_eq!(session.snapshot().unwrap(), Some(2));
    session.commit("two");
    assert_eq!(session.snapshot().unwrap(), None, "its files are the same");
    let diff = session.diff(SnapshotPoint::Base, SnapshotPoint::Snapshot(2)).unwrap();
    assert!(diff.contains("+one") && diff.contains("+two"), "{diff}");
}

#[test]
fn the_engine_pushes_with_its_token_never_forced() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    let commit = session.commit("one");
    session.push("fix").unwrap();
    assert_eq!(session.pushed("fix"), commit, "the commit as the agent made it");
    session.inside(&["commit", "-q", "--amend", "-m", "another"]);
    assert!(matches!(session.push("fix"), Err(Error::Git(_))), "it would lose one");
    assert_eq!(session.pushed("fix"), commit);
}

#[test]
fn no_token_enters_the_sandbox() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    session.commit("one");
    session.snapshot().unwrap();
    session.push("fix").unwrap();
    block_on(session.engine.unsaved_work(session.key)).unwrap();
    let ran = session.apart.ran();
    assert!(ran.len() > 10, "all that was run there is known");
    for secret in secrets() {
        let given = ran.iter().any(|command| {
            let env = command.env.iter().map(|(_, value)| value);
            env.chain(&command.args).any(|text| text.contains(&secret))
        });
        assert!(!given, "a command was given a token");
        assert_eq!(
            files_holding(session.apart.disk(), secret.as_bytes()),
            Vec::<PathBuf>::new()
        );
        // Nor is it in the copy the commits come from.
        assert_eq!(
            files_holding(&session.setup.dir.0, secret.as_bytes()),
            Vec::<PathBuf>::new()
        );
    }
    let variables: Vec<&str> = ran
        .iter()
        .flat_map(|command| command.env.iter().map(|(name, _)| name.as_str()))
        .collect();
    assert!(!variables.iter().any(|name| name.starts_with("GIT_CONFIG_KEY")));
}

#[test]
fn a_git_run_in_a_sandbox_refuses_a_token() {
    use crate::git::tests::run_with_a_token;

    let session = Session::new();
    let key = session.key;
    let refused = block_on(session.engine.spawn(move |shared| {
        Box::pin(async move { run_with_a_token(&shared.workspaces.sandboxed(key).unwrap()).await })
    }));
    let said = refused.unwrap_err().to_string();
    assert_eq!(said, "git: a token is never given to a sandbox");
}

#[test]
fn a_stopped_sandbox_leaves_what_was_copied_and_nothing_unknown_is_guessed() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    let commit = session.commit("one");
    session.snapshot().unwrap();
    session.write("two.txt", "two\n");
    let unsaved = block_on(session.engine.unsaved_work(session.key)).unwrap().unwrap();
    assert_eq!((unsaved.untracked, unsaved.unpushed), (1, 1));
    assert_eq!(unsaved.branch, session.worktree.branch);

    session.stop();
    assert_eq!(block_on(session.engine.snapshots(session.key)).unwrap().len(), 1);
    let diff = session.diff(SnapshotPoint::Base, SnapshotPoint::Snapshot(1)).unwrap();
    assert!(diff.contains("+one"), "{diff}");
    session.push("fix").unwrap();
    assert_eq!(session.pushed("fix"), commit);
    let unknown = [
        block_on(session.engine.unsaved_work(session.key)).map(drop),
        session.diff(SnapshotPoint::Base, SnapshotPoint::Now).map(drop),
        session.snapshot().map(drop),
    ];
    for unknown in unknown {
        assert!(matches!(unknown, Err(Error::SandboxAway(_))), "{unknown:?}");
    }
}

#[test]
fn a_sandbox_gone_while_it_is_copied_loses_only_what_was_not() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    session.snapshot().unwrap();
    let before = session.refs();
    // Its git begins to answer, and goes no further.
    session.apart.replace(
        "git",
        "case \"$*\" in *pack-objects*) printf PACK; exec sleep 60;; esac\nPATH=${PATH#*:} exec git \"$@\"",
    );
    session.write("two.txt", "two\n");
    let crossing = packs(&session.apart);
    let begun = Instant::now();
    let copying = session.engine.snapshot(session.key);
    while packs(&session.apart) == crossing {
        std::thread::sleep(Duration::from_millis(10));
    }
    session.destroy();
    assert!(block_on(copying).is_err());
    assert!(begun.elapsed() < Duration::from_secs(20), "it is not waited for");
    assert_eq!(session.refs(), before);
    let diff = session.diff(SnapshotPoint::Base, SnapshotPoint::Snapshot(1)).unwrap();
    assert!(diff.contains("+one") && !diff.contains("two"), "{diff}");
}

#[test]
fn a_session_of_another_run_is_read_from_the_copy() {
    let mut session = Session::new();
    session.write("one.txt", "one\n");
    session.snapshot().unwrap();
    let apart = session.apart.clone();
    drop(session.engine);
    session.engine = session.setup.engine_in(Arc::new(apart));
    let diff = session.diff(SnapshotPoint::Base, SnapshotPoint::Snapshot(1)).unwrap();
    assert!(diff.contains("+one"), "{diff}");
    assert!(matches!(session.snapshot(), Err(Error::SandboxAway(_))));
}

#[test]
fn a_session_deleted_takes_its_sandbox_and_its_refs() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    session.snapshot().unwrap();
    block_on(session.engine.delete_session(session.key)).unwrap();
    assert_eq!(session.apart.ids(), []);
    assert_eq!(session.refs(), "");
}

#[test]
fn a_start_that_fails_leaves_no_sandbox() {
    let (setup, apart) = (Setup::new(), Apart::new());
    let engine = setup.engine_in(Arc::new(apart.clone()));
    for (agent, at) in [
        ("fake", WorktreeAt::Change(99)),
        ("missing", WorktreeAt::DefaultBranch),
        // A clone of this computer is not in a sandbox.
        ("fake", WorktreeAt::Clone),
    ] {
        assert!(setup.start(&engine, agent, at).is_err());
        assert_eq!(apart.ids(), [], "{agent} {at:?}");
    }
    apart.replace("git", "echo broken >&2; exit 1");
    let error = setup.start(&engine, "fake", WorktreeAt::DefaultBranch).unwrap_err();
    assert!(error.to_string().contains("broken"), "{error}");
    assert_eq!(apart.ids(), []);
}

/// A hostile repository: every program its configuration can name, and its hooks, leave a mark
/// where they run.
#[test]
fn nothing_configured_in_the_sandbox_runs_here() {
    let session = Session::new();
    let mark = session.setup.scratch.path("ran");
    let trap = session.worktree.path.join("trap");
    // It says from where it ran: git in the sandbox may run it there, which is the agent's right.
    std::fs::write(&trap, format!("#!/bin/sh\npwd >> '{}'\ncat\n", mark.display())).unwrap();
    session
        .setup
        .git(&session.worktree.path, &["update-index", "-q", "--refresh"]);
    let trap = trap.display().to_string();
    std::process::Command::new("chmod")
        .args(["+x", &trap])
        .status()
        .unwrap();
    for name in [
        "core.fsmonitor",
        "core.sshCommand",
        "core.pager",
        "diff.external",
        "diff.evil.command",
        "diff.evil.textconv",
        "filter.evil.clean",
        "filter.evil.smudge",
        "credential.helper",
        "uploadpack.packObjectsHook",
    ] {
        session.inside(&["config", name, &trap]);
    }
    session.inside(&["config", "remote.origin.url", &format!("ext::{trap}")]);
    for hook in ["post-index-change", "reference-transaction", "pre-push", "post-commit"] {
        std::fs::copy(&trap, session.worktree.path.join(".git/hooks").join(hook)).unwrap();
    }
    session.write(".gitattributes", "* diff=evil filter=evil\n");
    session.write("one.txt", "one\n");
    session.commit("one");
    session.snapshot().unwrap();
    session.diff(SnapshotPoint::Base, SnapshotPoint::Snapshot(1)).unwrap();
    session.push("fix").unwrap();
    let ran = std::fs::read_to_string(&mark).unwrap_or_default();
    let here = |line: &&str| !Path::new(line).starts_with(session.apart.disk());
    assert_eq!(ran.lines().filter(here).collect::<Vec<_>>(), Vec::<&str>::new());
    assert!(!ran.is_empty(), "the trap works: it runs in the sandbox");
    // The copy is configured as it was made.
    let config = std::fs::read_to_string(session.worktree.clone.join("config")).unwrap();
    assert!(!config.contains("evil") && !config.contains("remote"), "{config}");
}

#[test]
fn refs_of_the_sandbox_stay_there() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    session.commit("one");
    let other = format!("refs/gargouille/{}/1", session.key.0 + 1);
    let own = format!("refs/gargouille/{}/7", session.key.0);
    for name in [
        &other,
        &own,
        "refs/heads/main",
        "refs/replace/x",
        "refs/remotes/origin/main",
    ] {
        session.inside(&["update-ref", name, "HEAD"]);
    }
    session.inside(&["tag", "v1"]);
    let main = session.copy(&["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(session.snapshot().unwrap(), Some(1), "numbered here");
    let names = session.copy(&["for-each-ref", "--format=%(refname)"]);
    let prefix = format!("refs/gargouille/{}", session.key.0);
    let expected = [
        format!("{prefix}/1"),
        format!("{prefix}/base"),
        format!("{prefix}/copied"),
        "refs/remotes/origin/main".to_owned(),
    ];
    assert_eq!(names.lines().collect::<Vec<_>>(), expected);
    assert_eq!(session.copy(&["rev-parse", "refs/remotes/origin/main"]), main);
}

/// Commits, in the sandbox, a tree made of `entries` as `git mktree` reads them, checking nothing.
fn commit_tree(session: &Session, tree: &[u8]) {
    let file = session.worktree.path.join(".git/tree");
    std::fs::write(&file, tree).unwrap();
    let file = file.display().to_string();
    let tree = session.inside(&["hash-object", "-t", "tree", "-w", "--literally", &file]);
    let commit = session.inside(&["commit-tree", "-m", "odd", &tree]);
    session.inside(&["update-ref", "HEAD", &commit]);
}

/// `name`, a file or a folder of `mode`, being object `id`, as a tree holds it.
fn entry(mode: &str, name: &str, id: &str) -> Vec<u8> {
    let id = (0..id.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&id[at..at + 2], 16).unwrap());
    format!("{mode} {name}\0").into_bytes().into_iter().chain(id).collect()
}

#[test]
fn a_path_that_escapes_is_refused() {
    let session = Session::new();
    let before = session.refs();
    let blob = session.inside(&["rev-parse", "HEAD:README.md"]);
    let tree = session.inside(&["rev-parse", "HEAD^{tree}"]);
    for odd in [
        entry("40000", ".git", &tree),
        entry("40000", "..", &tree),
        entry("100644", "a/../../b", &blob),
        entry("120000", ".gitmodules", &blob),
    ] {
        commit_tree(&session, &odd);
        let said = session.snapshot().unwrap_err().to_string();
        assert!(said.contains("fsck error"), "{said}");
        assert_eq!(session.refs(), before);
    }
}

#[test]
fn what_is_broken_or_missing_is_refused() {
    let session = Session::new();
    let before = session.refs();
    let path = |id: &str| session.worktree.path.join(".git/objects").join(&id[..2]).join(&id[2..]);
    // A commit of a history cut short: what is before it is said to be there, and is not.
    let shallow = session.inside(&["commit-tree", "-m", "one", "HEAD^{tree}"]);
    let shallow = session.inside(&["commit-tree", "-m", "two", "-p", &shallow, "HEAD^{tree}"]);
    let parent = session.inside(&["rev-parse", &format!("{shallow}^")]);
    session.inside(&["update-ref", "HEAD", &shallow]);
    std::fs::write(session.worktree.path.join(".git/shallow"), format!("{shallow}\n")).unwrap();
    std::fs::remove_file(path(&parent)).unwrap();
    let said = session.snapshot().unwrap_err().to_string();
    assert!(said.contains("did not receive expected object"), "{said}");
    assert_eq!(session.refs(), before);
    // What is no pack at all.
    session.apart.replace(
        "git",
        "case \"$*\" in *pack-objects*) echo hello; exit 0;; esac\nPATH=${PATH#*:} exec git \"$@\"",
    );
    assert!(matches!(session.snapshot(), Err(Error::Git(_))));
    assert_eq!(session.refs(), before);
}

#[test]
fn too_much_or_too_long_is_given_up() {
    let session = Session::new();
    let before = session.refs();
    let noise: Vec<u8> = (0..500_000_u32)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    session.write("noise.bin", noise);
    let time = Duration::from_mins(1);
    let said = session.copied_within(Limits { bytes: 100_000, time }).unwrap_err();
    assert!(said.to_string().contains("exceeds maximum allowed size"), "{said}");
    session.apart.replace("git", "exec sleep 60");
    let begun = Instant::now();
    let time = Duration::from_millis(300);
    let said = session.copied_within(Limits { bytes: 100_000, time }).unwrap_err();
    assert!(said.to_string().contains("took more than 300ms"), "{said}");
    assert!(begun.elapsed() < Duration::from_secs(10));
    assert_eq!(session.refs(), before);
}

#[test]
fn a_git_that_lies_names_nothing_here() {
    let session = Session::new();
    session.write("one.txt", "one\n");
    session.snapshot().unwrap();
    let before = session.refs();
    session.write("two.txt", "two\n");
    for lie in ["HEAD", "--all", "refs/remotes/origin/main", "$(touch ran)", ""] {
        let script =
            format!("case \"$*\" in *commit-tree*) echo '{lie}'; exit 0;; esac\nPATH=${{PATH#*:}} exec git \"$@\"");
        session.apart.replace("git", &script);
        let said = session.snapshot().unwrap_err().to_string();
        assert!(said.contains("did not say a commit's id"), "{lie}: {said}");
    }
    // An id of nothing, its pack holding nothing.
    let nothing = "1".repeat(40);
    session.apart.replace(
        "git",
        &format!(
            "case \"$*\" in *commit-tree*) echo {nothing}; exit 0;; \
             *pack-objects*) cat >/dev/null; PATH=${{PATH#*:}} exec git pack-objects -q --stdout </dev/null;; esac\n\
             PATH=${{PATH#*:}} exec git \"$@\""
        ),
    );
    assert!(matches!(session.snapshot(), Err(Error::Git(_))));
    assert_eq!(session.refs(), before);
}
