//! A session as Gargouille stores it: who it is with, where, what it is about, and its
//! transcript. Gargouille keeps the transcript itself: nothing depends on the agent replaying it.
//!
//! A session has Gargouille's own id ([`SessionKey`]) besides the agent's ([`SessionId`]): two
//! agents may name sessions alike, and a session outlives the agent process it ran in.

use std::path::PathBuf;
use std::sync::Arc;

use crate::{ItemKey, Timestamp};

use super::{
    Attachment, BackgroundWork, CloseReason, Command, CompactionStatus, ConfigOption, Cost, MessageRole,
    NoticeSeverity, PermissionAnswer, PermissionRequest, Plan, PlanEntry, PromptBlock, Question, QuestionAnswer,
    SessionContent, SessionId, Subagent, SummaryContent, Terminal, ToolCall, ToolContent, Update,
};

/// A stored session, as Gargouille names it: never reused, even once deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionKey(pub i64);

impl std::fmt::Display for SessionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session {}", self.0)
    }
}

/// Whether a stored session has an agent attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    /// Its agent runs: it takes prompts.
    Open,
    /// No agent runs for it (Gargouille restarted, the agent ended, or it was imported): it is
    /// history until resumed.
    Detached,
    /// The user closed it: its agent was stopped.
    Closed,
}

impl SessionStatus {
    /// As stored: `open`, `detached`, `closed`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Detached => "detached",
            Self::Closed => "closed",
        }
    }
}

impl std::str::FromStr for SessionStatus {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        match text {
            "open" => Ok(Self::Open),
            "detached" => Ok(Self::Detached),
            "closed" => Ok(Self::Closed),
            _ => Err(()),
        }
    }
}

/// What a session is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAbout {
    /// An item of a source.
    Item(ItemKey),
}

/// How a session's system prompt reached its agent, once it did: it is sent once per session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemPromptSent {
    /// As ACP's `systemPrompt` (`append`), when the session was opened: sent again with each
    /// resume, as ACP asks.
    Acp,
    /// Before the text of the session's first prompt the agent took (one it failed or refused
    /// carried it too), the agent not taking a system prompt: never again.
    Prompt,
}

impl SystemPromptSent {
    /// As stored: `acp`, `prompt`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acp => "acp",
            Self::Prompt => "prompt",
        }
    }
}

impl std::str::FromStr for SystemPromptSent {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        match text {
            "acp" => Ok(Self::Acp),
            "prompt" => Ok(Self::Prompt),
            _ => Err(()),
        }
    }
}

/// How to start a session, beyond its agent and folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartOptions {
    /// Directories the agent may work in besides the folder, absolute (ACP
    /// `additionalDirectories`): only with an agent that takes them.
    pub additional_directories: Vec<PathBuf>,
    /// What the session is about.
    pub about: Option<SessionAbout>,
    /// Instructions Gargouille trusts, for the whole session; blank is none.
    pub system_prompt: Option<String>,
    /// Items the user links to it from the start, in order (those it was started with: the
    /// inbox's selection, say); stored linked with it.
    pub links: Vec<ItemKey>,
}

/// Where a session works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Workplace {
    /// In this folder, the user's.
    Folder(PathBuf),
    /// In a new empty folder of its own, made under this root (made too when missing), named for
    /// when it starts; deleted, the session takes it with it only while it is still empty.
    NewFolderIn(PathBuf),
    /// In git: in a worktree of the clone `clone` (or in the clone itself), as `request` says.
    Worktree {
        /// The clone.
        clone: PathBuf,
        /// Where in it, and through which connection.
        request: super::WorktreeRequest,
    },
    /// In git, as [`Worktree`](Self::Worktree), in a repository without a clone: cloned first,
    /// where the user keeps theirs.
    ToClone {
        /// Where in it, and through which connection.
        request: super::WorktreeRequest,
    },
}

/// A session not started yet: what it will start with once its first message is sent
/// (`Engine::start_with_message`). Until then it costs nothing: no agent runs, no folder or
/// worktree is made, nothing is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDraft {
    /// Its agent's id in `agents.toml`.
    pub agent: String,
    /// Where it will work.
    pub workplace: Workplace,
    /// How it will start, beyond its agent and folder.
    pub options: StartOptions,
    /// What its starter did for it already (looked for its repository, say): the first steps of
    /// its start.
    pub before: super::StartSteps,
}

/// The message that starts a session ([`SessionDraft`]): the user's text, what they attached,
/// and the items its agent reads with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirstMessage {
    /// What the user wrote; left out when blank.
    pub text: String,
    /// What they attached, in order.
    pub attachments: Vec<Attachment>,
    /// The items its agent reads with it, in order (those it was started about, those the text
    /// mentions): given as a session's first message gives them, after the text and attachments.
    pub items: Vec<ItemKey>,
    /// Review comments the user picked to give its agent, before the items: cited as for a
    /// session running (`Engine::review_prompt`), once it started in its folder.
    pub review: Option<FirstReview>,
}

/// Review comments that are a session's first message ([`FirstMessage::review`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstReview {
    /// The pull or merge request reviewed.
    pub item: ItemKey,
    /// The threads and drafts picked, in the order of the change.
    pub comments: Vec<crate::ReviewComment>,
    /// The files they are on, with their patches.
    pub files: Vec<crate::ChangedFile>,
}

/// A folder of the user's.
impl From<PathBuf> for Workplace {
    fn from(folder: PathBuf) -> Self {
        Self::Folder(folder)
    }
}

/// A stored session, as lists show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    /// Gargouille's id for it.
    pub key: SessionKey,
    /// Its agent's id in `agents.toml`.
    pub agent: String,
    /// The agent's id for it.
    pub agent_session: SessionId,
    /// Its folder, absolute.
    pub folder: PathBuf,
    /// The directories the agent may work in besides the folder, absolute, in order.
    pub additional_directories: Vec<PathBuf>,
    /// What it is about.
    pub about: Option<SessionAbout>,
    /// The user's title for it, when they renamed it.
    pub title: Option<String>,
    /// The agent's title for it, as it last told.
    pub agent_title: Option<String>,
    /// When it was started (or imported).
    pub created_at: Timestamp,
    /// When something about it last changed: its transcript, its title, its state.
    pub updated_at: Timestamp,
    /// When its last message was said, by the user or the agent.
    pub last_message_at: Option<Timestamp>,
    /// When the user marked it done.
    pub done_at: Option<Timestamp>,
    /// The agent ended a turn or asked something since the user last read it.
    pub unread: bool,
    /// How its system prompt (read with its transcript, not in lists) reached the agent, once it did.
    pub system_prompt_sent: Option<SystemPromptSent>,
    /// Whether an agent is attached. A sub-agent's is its root's: its agent is the root's.
    pub status: SessionStatus,
    /// The session that announced it, for a sub-agent's session: it is listed with its parent
    /// (`subagents`), not among the sessions, and goes with it. Never changes.
    pub parent: Option<SessionKey>,
    /// What its parent says about it, for a sub-agent's session.
    pub subagent: Option<Subagent>,
    /// The work it runs independently of its foreground work, as its agent last listed it (ACP
    /// v2): `None` when the agent does not report it, or no longer runs for it (its activity is
    /// then not known: resumed, detached, closed). An empty list: nothing runs. Read with the
    /// tool calls and terminals it names.
    pub background: Option<Vec<BackgroundWork>>,
    /// The items linked to it (by the user, or offered and linked), by item: those it is
    /// listed with, besides what it is about.
    pub linked: Vec<ItemKey>,
}

impl SessionSummary {
    /// The title shown: the user's, else (a sub-agent's) its parent's name for it, else the
    /// agent's.
    #[must_use]
    pub fn shown_title(&self) -> Option<&str> {
        self.title
            .as_deref()
            .or_else(|| self.subagent.as_ref().and_then(|subagent| subagent.title.as_deref()))
            .or(self.agent_title.as_deref())
    }
}

/// A sub-agent as its parent's session shows its progress.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentProgress {
    /// Its session.
    pub summary: SessionSummary,
    /// The checklist it is on, as [`Transcript::plan`].
    pub plan: Vec<PlanEntry>,
    /// Whether something about it changed since the user last wrote to its parent.
    pub since_prompt: bool,
}

/// How full a session's context is, and what it has cost: the latest only.
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    /// Tokens in the context.
    pub used: u64,
    /// The context's size, in tokens.
    pub size: u64,
    /// What the session has cost so far, when the agent said.
    pub cost: Option<Cost>,
}

/// A stored session with its transcript: all of it, or a [`Window`] of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    /// The session.
    pub summary: SessionSummary,
    /// The system prompt it was started with.
    pub system_prompt: Option<String>,
    /// How its first message started it, step by step; `None` when none did.
    pub start: Option<super::StartSteps>,
    /// What was said and done, in order: every entry, or the window's.
    pub entries: Vec<TranscriptEntry>,
    /// The steps of the checklist it is on, wherever its entry is in the transcript (a window may
    /// not hold it): of its [`Plan::Items`], the one that changed last. Empty
    /// without one, when the agent emptied it, and once every step is done and the user wrote
    /// again.
    pub plan: Vec<PlanEntry>,
    /// Its config options, as the agent last told: not their history.
    pub config_options: Vec<ConfigOption>,
    /// The slash commands the agent last offered. A sub-agent's are for display only: never
    /// offered as input, to it or to its parent.
    pub commands: Vec<Command>,
    /// Its usage, as the agent last told: its own. A session's cost already includes its
    /// sub-agents': never add theirs to it.
    pub usage: Option<Usage>,
}

/// Which entries of a transcript to read, in order: an open transcript reads its last ones,
/// earlier ones as the user scrolls up, and the ones a change names
/// (its `from_seq`) again. A window's tool calls come without their body ([`ToolCallContent`]):
/// [`TranscriptEntry::body_bytes`] says how large it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// The last `n` entries.
    Last(usize),
    /// The `count` entries just before the one at `seq`.
    Before {
        /// The entry they precede (not included).
        seq: i64,
        /// How many, at most.
        count: usize,
    },
    /// The entry at `seq` and every one after it: what replaces the entries from `seq` on after
    /// a change (an entry no longer there was removed).
    From(i64),
}

/// A tool call's body: what it produced or proposes and what the agent gave it, possibly large.
/// A [`Window`] leaves it out of the tool calls it reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCallContent {
    /// What it produced or proposes.
    pub content: Option<Vec<ToolContent>>,
    /// What the agent gave the tool, as compact JSON text.
    pub raw_input: Option<String>,
}

/// One entry of a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptEntry {
    /// Its place in the transcript, from 1: it never changes, and a later entry has a greater one
    /// (a removed plan leaves a gap).
    pub seq: i64,
    /// When it was first seen.
    pub at: Timestamp,
    /// When it last changed (a message growing, a tool call patched).
    pub updated_at: Timestamp,
    /// What it is.
    pub entry: Entry,
    /// A tool call read without its body (a [`Window`]): the body's size in bytes, its
    /// `content` and `raw_input` left `None` here. `None` when the entry is whole.
    pub body_bytes: Option<u64>,
}

/// What a transcript holds: the session's updates, folded. A message is one entry that grows
/// with its chunks; a tool call one entry, patched; a plan one entry per id, replaced.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entry {
    /// A message: the user's prompt, the agent's answer or its reasoning.
    Message {
        /// Who speaks.
        role: MessageRole,
        /// The message's id, when the agent gave one.
        id: Option<String>,
        /// Its text, every chunk appended. For the user's prompt, its text blocks, joined by a blank
        /// line.
        text: String,
        /// The user's prompt's blocks, in order, when it held more than one text block: each text
        /// whole, the rest without its payload (images, audio and embedded resources are read
        /// apart, block by block: `Reader::prompt_content`, `Engine::prompt_content`). Empty
        /// otherwise: the message is its text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<PromptBlock>,
    },
    /// A tool call, as last patched.
    ToolCall(ToolCall),
    /// A plan, as last replaced.
    Plan {
        /// Its id.
        id: String,
        /// The plan.
        plan: Plan,
    },
    /// A permission request, and how it ended.
    Permission {
        /// What was asked.
        request: PermissionRequest,
        /// The user's answer, when they gave one.
        answer: Option<PermissionAnswer>,
        /// Why it stopped waiting, once it did.
        closed: Option<CloseReason>,
    },
    /// A question, and how it ended.
    Question {
        /// What was asked.
        question: Question,
        /// The user's answer, when they gave one.
        answer: Option<QuestionAnswer>,
        /// Why it stopped waiting, once it did.
        closed: Option<CloseReason>,
    },
    /// A notice, where it arrived.
    Notice {
        /// How it presents itself.
        severity: NoticeSeverity,
        /// Plain text.
        title: String,
        /// More, plain text.
        description: Option<String>,
    },
    /// A message to or from another session, as last patched: never the user's words.
    SessionMessage {
        /// Its id.
        id: String,
        /// The session that sent it, when known.
        sender: Option<SessionId>,
        /// The session it is addressed to, when known.
        recipient: Option<SessionId>,
        /// In the recipient's transcript, the id of the same message in the sender's.
        sender_message: Option<String>,
        /// In the sender's transcript, the id of the same message in the recipient's.
        recipient_message: Option<String>,
        /// What it says, in order (adjacent pieces of text joined).
        content: Vec<SessionContent>,
    },
    /// A terminal of the agent's, as last patched: its output is read apart
    /// (`Reader::terminal_output`, `Engine::terminal_output`), never with a transcript.
    Terminal(Terminal),
    /// A compaction of the context, as last patched.
    Compaction {
        /// Its id.
        id: String,
        /// Where it stands.
        status: CompactionStatus,
        /// What the context keeps.
        summary: Vec<SummaryContent>,
        /// What went wrong.
        error: Option<String>,
    },
    /// What the user did on an item the session is about or links, in Gargouille: told to the
    /// agent with the user's next prompt.
    ItemEvent(crate::ItemEvent),
}

/// Something about a session, as the engine publishes it: Gargouille's session, and what its
/// agent told. Cloning it is cheap: the update is shared (with every listener, and with the
/// writer of the session's transcript), never copied.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEvent {
    /// The stored session; `None` for a question asked outside any session (while an agent
    /// starts).
    pub session: Option<SessionKey>,
    /// What happened.
    pub update: Arc<Update>,
}

/// A session an agent lists (ACP `session/list`): possibly started elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSession {
    /// The agent's id for it.
    pub id: SessionId,
    /// Its folder, absolute.
    pub folder: PathBuf,
    /// The directories it works in besides the folder, as the agent reported them.
    pub additional_directories: Vec<PathBuf>,
    /// The agent's title for it.
    pub title: Option<String>,
    /// When it was last active, when the agent said (and it parses).
    pub updated_at: Option<Timestamp>,
    /// The stored session it is, when Gargouille has it already.
    pub stored: Option<SessionKey>,
}

/// What became of a session at its agent when the user deleted it: it is deleted from
/// Gargouille in any case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentDeletion {
    /// The agent deleted it too (`session/delete`; an unknown session counts as deleted).
    Deleted,
    /// The agent does not delete sessions: it may still list it.
    Unsupported,
    /// The agent could not be asked, or failed: it may still list it.
    Failed(super::AgentFailure),
}
