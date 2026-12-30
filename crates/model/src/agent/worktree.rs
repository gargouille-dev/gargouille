//! A session working in git: the worktree it runs in, the snapshots taken at the end of its turns,
//! pushing its branch on the user's click, and the pull or merge requests linked to it.
//!
//! Gargouille's own git operations (a clone, a fetch, a push the user asked for) use the
//! connection's token; the agent never gets it.

use std::path::PathBuf;

use crate::{ItemKey, Timestamp};

/// Where a new session works, in git: asked with [`StartOptions`](super::StartOptions), the clone
/// being the folder the session is started in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRequest {
    /// The connection the repository is read through: its token is the one Gargouille's git
    /// uses, its source looks up and opens pull or merge requests.
    pub connection: String,
    /// The repository at the source: `acme/widget`, `group/sub/app`.
    pub repository: String,
    /// What the session works on.
    pub at: WorktreeAt,
}

/// What a session works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeAt {
    /// A worktree of its own at the head of pull or merge request `number`, on a new branch.
    Change(u64),
    /// A worktree of its own at the repository's default branch, as the source has it, on a new
    /// branch.
    DefaultBranch,
    /// The clone itself: no worktree is created, and none is removed.
    Clone,
}

/// Where a session works, in git, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Where the session works, absolute: its folder, as seen from its sandbox when it has one of its
    /// own.
    pub path: PathBuf,
    /// The clone it is a worktree of, absolute: the same as `path` for the clone itself; the
    /// engine's copy of the repository for one in a sandbox.
    pub clone: PathBuf,
    /// The branch Gargouille created for it, checked out there.
    pub branch: Option<String>,
    /// Gargouille created the worktree: it goes with the session (never the clone itself).
    pub created: bool,
    /// The connection the repository is read through.
    pub connection: String,
    /// The repository at the source.
    pub repository: String,
}

/// The state of a session's worktree at the end of one of its turns: a commit under
/// `refs/gargouille/<session>/<number>`, its working tree's files (untracked ones too, ignored
/// ones not), the previous snapshot its parent (the first's: the worktree's `HEAD` when the session
/// started).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// From 1, in order.
    pub number: u64,
    /// Its commit.
    pub commit: String,
    /// When it was taken.
    pub at: Timestamp,
}

/// A state of a session's worktree a diff starts or ends at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotPoint {
    /// Where the session started: the worktree's `HEAD` then (what the agent committed since is
    /// after it).
    Base,
    /// Snapshot `number`.
    Snapshot(u64),
    /// The working tree now, untracked files too, ignored ones not.
    Now,
}

/// What to push, on the user's click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushOptions {
    /// The branch at the source the worktree's `HEAD` goes to: created, or moved forward (never
    /// forced).
    pub branch: String,
    /// A pull or merge request to open from it once it is pushed.
    pub open_change: Option<OpenChange>,
}

/// A pull or merge request to open after a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenChange {
    /// Its title.
    pub title: String,
    /// Its description.
    pub body: String,
    /// The branch it goes into.
    pub base: String,
}

/// What a push did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pushed {
    /// The branch pushed to.
    pub branch: String,
    /// The pull or merge request opened, linked to the session.
    pub change: Option<ItemKey>,
    /// Its page.
    pub url: Option<String>,
}

/// What deleting a session would lose of the worktree Gargouille created for it: what is not
/// committed, and the commits made since it started that are on no branch at the source (as the
/// clone knows them, or as Gargouille pushed them). Never about the clone itself, which stays.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnsavedWork {
    /// The worktree's branch.
    pub branch: Option<String>,
    /// Files changed, added or deleted and not committed (tracked ones).
    pub changed: usize,
    /// Files not tracked, ignored ones not counted.
    pub untracked: usize,
    /// Commits since the session started that were never pushed.
    pub unpushed: usize,
}

impl UnsavedWork {
    /// Nothing would be lost.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.changed == 0 && self.untracked == 0 && self.unpushed == 0
    }
}

/// A repository a connection lists, for the clone picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedRepository {
    /// Its path at the source: `acme/widget`, `group/sub/app`.
    pub path: String,
    /// Its default branch, when the source says it.
    pub default_branch: Option<String>,
}

/// The repositories a connection listed, as cached, and when it listed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryList {
    /// In the order the source gave them (the most recently active first, where it can).
    pub repositories: Vec<ListedRepository>,
    /// When they were read.
    pub read_at: Timestamp,
}

/// A repository at a source, as a connection reaches it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceRepository {
    /// The connection.
    pub connection: String,
    /// Its path at the source: `acme/widget`, `group/sub/app`.
    pub repository: String,
}

/// A git clone already on this machine: one of the user's, found under the folders where they
/// keep them, or one of Gargouille's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalClone {
    /// Its folder, absolute.
    pub path: PathBuf,
    /// The repositories its remotes are, among the connections' (none when no remote is one of
    /// theirs): `origin`'s first, the others by remote name.
    pub repositories: Vec<SourceRepository>,
    /// Gargouille's own clone (under its data directory), rather than one of the user's.
    pub gargouille: bool,
}

/// A repository a new session can work in, as a picker lists it: a clone on this machine, or a
/// repository a connection lists that is not cloned here yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryChoice {
    /// A clone on this machine.
    Cloned(LocalClone),
    /// A repository a connection lists, no clone here being one of its remotes.
    NotCloned {
        /// The connection.
        connection: String,
        /// The repository.
        repository: ListedRepository,
        /// Where it would be cloned for a session (`Engine::clone_for_session`): under the
        /// first clone root there is, by its forge's host and its path there.
        destination: PathBuf,
    },
}

/// An item linked to a session, or offered for linking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLink {
    /// The item: a pull or merge request.
    pub item: ItemKey,
    /// Where it stands.
    pub state: LinkState,
    /// How it was found.
    pub found: LinkFound,
    /// When it was found, or linked by the user.
    pub at: Timestamp,
}

/// Where a link stands. An item is never linked without the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Found at the end of a turn, offered: the user links it or dismisses it.
    Suggested,
    /// The user linked it.
    Linked,
    /// The user dismissed it: not offered again.
    Dismissed,
}

impl LinkState {
    /// As stored: `suggested`, `linked`, `dismissed`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Suggested => "suggested",
            Self::Linked => "linked",
            Self::Dismissed => "dismissed",
        }
    }
}

impl std::str::FromStr for LinkState {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        match text {
            "suggested" => Ok(Self::Suggested),
            "linked" => Ok(Self::Linked),
            "dismissed" => Ok(Self::Dismissed),
            _ => Err(()),
        }
    }
}

/// How an item came to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkFound {
    /// Named by the agent: in a tool call of a turn (its content or its input), or in its last
    /// message.
    Named,
    /// The pull or merge request of a branch pushed from the worktree during a turn: found so by
    /// earlier versions, in the links stored then; none is any more.
    Pushed,
    /// Opened by Gargouille when the user pushed ([`PushOptions::open_change`]).
    Opened,
    /// Linked by the user: offered and linked by hand, or one of the items the session was started
    /// with (any item: an issue, a ticket, not only a pull or merge request).
    User,
}

impl LinkFound {
    /// As stored: `tool_call` (named by the agent, there or in a message), `pushed`, `opened`, `user`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Named => "tool_call",
            Self::Pushed => "pushed",
            Self::Opened => "opened",
            Self::User => "user",
        }
    }
}

impl std::str::FromStr for LinkFound {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        match text {
            "tool_call" => Ok(Self::Named),
            "pushed" => Ok(Self::Pushed),
            "opened" => Ok(Self::Opened),
            "user" => Ok(Self::User),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_states_and_origins_read_back_as_stored() {
        for state in [LinkState::Suggested, LinkState::Linked, LinkState::Dismissed] {
            assert_eq!(state.as_str().parse(), Ok(state));
        }
        for found in [LinkFound::Named, LinkFound::Pushed, LinkFound::Opened, LinkFound::User] {
            assert_eq!(found.as_str().parse(), Ok(found));
        }
        assert_eq!("other".parse::<LinkState>(), Err(()));
    }
}
