//! Sessions with coding agents, as plain types: what an agent streams and what a session is
//! doing. Shaped like the Agent Client Protocol's v2: a message is chunks with a role and an id, a
//! tool call is one upsert, a plan is replaced whole, a session has a state. The protocol versions
//! are mapped onto them by `gargouille-agent`.
//!
//! What an agent asks the user (a permission, a question) is in `requests`: never answered for
//! them. A session's config options are in `config`; its commands, usage, notices and
//! compactions in `info`. A session as Gargouille stores it, with its transcript, is in `stored`.
//! What a prompt holds (text, resource links, images, audio, embedded resources) is in `prompt`;
//! what the user attaches to one (an image pasted, a file), and how each goes, in `attachment`.
//! Sub-agents (child sessions an agent announces) and messages between sessions are in
//! `subagent`. Background work (ACP v2 only: the list of what runs independently of a session's
//! foreground work, tool calls that outlive their turn, the agent's terminals) is in `background`.
//! What starting a session does, step by step, is in `start`.
//! A session working in git (its worktree, snapshots, pushing, linked pull or merge requests) is in
//! `worktree`. Whether an agent is signed in and its accounts (ACP `auth/status`) are in
//! `sign_in`; the LLM providers it lets the client configure (ACP `providers/*`) in `provider`.

mod attachment;
mod background;
mod config;
mod info;
mod prompt;
mod provider;
mod requests;
mod sign_in;
mod start;
mod stored;
mod subagent;
mod worktree;

use std::path::PathBuf;

pub use attachment::{
    Attachment, AttachmentError, Delivery, MAX_ATTACHMENT_BYTES, Undeliverable, file_mime_type, image_type,
    is_image_file,
};
pub use background::{
    BackgroundWork, ExitStatus, MAX_BACKGROUND, Terminal, TerminalCapabilities, TerminalSize, TerminalUpdate,
    ToolCapabilities,
};
pub use config::{
    ConfigCategory, ConfigChoice, ConfigChoices, ConfigError, ConfigGroup, ConfigKind, ConfigOption, ConfigValue,
};
pub use info::{Command, CompactionStatus, Cost, NoticeSeverity, Patch, SummaryContent};
pub use prompt::{
    Data, MAX_BLOCK_BYTES, MAX_PROMPT_BYTES, PromptBlock, PromptContent, PromptError, PromptKind, PromptProblem,
    ResourceBody, Unsupported, file_path, file_uri, is_file_uri, uri_name,
};
pub use provider::{
    AgentProvider, HeaderValue, ModelAccess, ProviderAccess, ProviderForm, ProviderRoute, ProviderSetting,
};
pub use requests::{
    AnswerError, ChoiceOption, CloseReason, Field, FieldKind, PermissionAnswer, PermissionCommand, PermissionKind,
    PermissionOption, PermissionRequest, Question, QuestionAnswer, RequestId, TextFormat, Value,
};
pub use sign_in::{Account, SignInState, SignInStatus};
pub use start::{StartAction, StartStep, StartSteps, StepProgress};
pub use stored::{
    AgentDeletion, AgentSession, Entry, FirstMessage, FirstReview, SessionAbout, SessionDraft, SessionEvent,
    SessionKey, SessionStatus, SessionSummary, StartOptions, SubagentProgress, SystemPromptSent, ToolCallContent,
    Transcript, TranscriptEntry, Usage, Window, Workplace,
};
pub use subagent::{
    MAX_SUBAGENTS, SessionContent, SessionMessage, Subagent, SubagentCapabilities, SubagentState, SubagentStop,
    SubagentUpdate,
};
pub use worktree::{
    LinkFound, LinkState, ListedRepository, LocalClone, OpenChange, PushOptions, Pushed, RepositoryChoice,
    RepositoryList, SessionLink, Snapshot, SnapshotPoint, SourceRepository, UnsavedWork, Worktree, WorktreeAt,
    WorktreeRequest,
};

/// A session, as the agent named it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub String);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Something about one of an agent's sessions: what it streamed, or its state.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// The session; `None` for a question the agent asks outside any session (while signing in or
    /// opening one: a request-scoped question), and when it closes.
    pub session: Option<SessionId>,
    /// What happened.
    pub update: Update,
}

/// One update of a session.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    /// A chunk of a message, appended to it.
    Message(MessageChunk),
    /// A tool call started or changed.
    ToolCall(ToolCall),
    /// A plan, whole: it replaces the plan with the same id, whatever its type. An empty
    /// checklist is empty, and may be hidden.
    Plan {
        /// The plan's id, unique in the session.
        id: String,
        /// The plan.
        plan: Plan,
    },
    /// The plan with this id is gone (cancelled): an id not known is ignored.
    PlanRemoved {
        /// The plan's id.
        id: String,
    },
    /// The session's config options, all of them in the agent's order: they replace the ones
    /// before.
    ConfigOptions(Vec<ConfigOption>),
    /// The slash commands the agent offers, all of them: they replace the ones before. A
    /// sub-agent's are for display only: never offered as input, to it or to its parent.
    Commands(Vec<Command>),
    /// How full the session's context is, and what it has cost: the session's own. Its cost
    /// already includes its sub-agents': a child's is never added to its parent's.
    Usage {
        /// Tokens in the context.
        used: u64,
        /// The context's size, in tokens.
        size: u64,
        /// What the session has cost so far: a patch (unchanged when the agent leaves it out,
        /// `Cleared` when it no longer says).
        cost: Patch<Cost>,
    },
    /// Something for the user to see now, not part of the conversation: the agent never replays
    /// it, and nothing depends on it being seen. Gargouille's own transcript keeps it where it
    /// arrived.
    Notice {
        /// How it presents itself.
        severity: NoticeSeverity,
        /// Plain text, never empty, standing alone.
        title: String,
        /// More, plain text.
        description: Option<String>,
    },
    /// A compaction of the context started or changed: a patch of the compaction with this id,
    /// placed where it was first seen. One first seen starts in progress, without a summary or
    /// an error.
    Compaction {
        /// Its id, unique in the session.
        id: String,
        /// Where it stands; `None` leaves it (in progress for one first seen).
        status: Option<CompactionStatus>,
        /// What the context keeps, replaced whole; `Cleared` empties it.
        summary: Patch<Vec<SummaryContent>>,
        /// What went wrong, for the user.
        error: Patch<String>,
    },
    /// A piece appended to a compaction's summary; a compaction first seen here is in progress.
    CompactionSummary {
        /// The compaction's id.
        id: String,
        /// The piece.
        content: SummaryContent,
    },
    /// The session's title or last activity changed: a patch.
    SessionInfo {
        /// Its title.
        title: Patch<String>,
        /// When it was last active, ISO 8601 as the agent sent it.
        updated_at: Patch<String>,
    },
    /// What the session is doing.
    State(SessionState),
    /// The work the session runs independently of its foreground work, as the agent listed it
    /// with its state (ACP v2 only), told before that state: a snapshot replacing the list.
    /// `None`: the agent does not report it (any more), which never says that nothing runs.
    /// Given only once the agent reported a list, and only when it changes.
    Background(Option<Vec<BackgroundWork>>),
    /// A terminal of the agent's created or patched (ACP v2 only).
    Terminal(TerminalUpdate),
    /// Bytes a terminal's process wrote, appended to its output (ACP v2 only); a terminal first
    /// seen here is created.
    TerminalOutput {
        /// The terminal's id.
        id: String,
        /// The bytes, decoded: a chunk may split a character or an escape sequence.
        data: Data,
    },
    /// The session announces a child (its first for that child: the session is its parent for
    /// good), or patches what it says about one. The child's own updates carry the child's id.
    Subagent(SubagentUpdate),
    /// A message to or from another session, created or patched (by id).
    SessionMessage(SessionMessage),
    /// A piece appended to a message to or from another session; one first seen here is created.
    SessionMessageChunk {
        /// The message's id.
        id: String,
        /// The piece.
        content: SessionContent,
    },
    /// The agent asks the user to allow a tool call; it waits until answered or closed.
    PermissionRequested(PermissionRequest),
    /// The agent asks the user a question (a form); it waits until answered or closed.
    QuestionAsked(Question),
    /// The user answered a permission request or a question: told once the answer is accepted and
    /// before it is sent, so before [`Update::RequestClosed`] and anything the agent says after
    /// reading it. A request closed otherwise (cancelled, withdrawn, stopped) is not answered.
    RequestAnswered {
        /// The request.
        id: RequestId,
        /// The user's answer.
        answer: RequestAnswer,
    },
    /// A permission request or a question is no longer waiting: the app stops showing it.
    RequestClosed {
        /// The request.
        id: RequestId,
        /// Why.
        why: CloseReason,
    },
    /// The agent's sign-in state and accounts changed (ACP `auth/status_update`, only from an
    /// agent that advertised `auth.status`): a snapshot replacing the one before. About the agent,
    /// not a session: its event has none.
    SignInStatus(SignInStatus),
    /// Anything else (modes, which are not used; non-text content; updates of a later version…):
    /// not shown yet.
    Other,
}

/// The user's answer to a permission request or to a question.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestAnswer {
    /// To a permission request.
    Permission(PermissionAnswer),
    /// To a question.
    Question(QuestionAnswer),
}

/// A chunk of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageChunk {
    /// Who speaks.
    pub role: MessageRole,
    /// The message it belongs to: a new id starts a new message. Optional in ACP v1.
    pub id: Option<String>,
    /// The text, appended to the message's.
    pub text: String,
    /// The text replaces the message's instead (empty clears it): ACP v2's whole-message updates
    /// (`agent_message`…). An empty text that does not replace only creates the message where it
    /// is first seen.
    pub replaces: bool,
}

/// Who a message is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    /// The user, as the agent replays it.
    User,
    /// The agent's answer.
    Agent,
    /// The agent's reasoning.
    Thought,
}

/// A tool call, created or patched: a field left `None` is unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolCall {
    /// Its id, unique in the session.
    pub id: String,
    /// What it does, for the user.
    pub title: Option<String>,
    /// What kind of tool it is.
    pub kind: Option<ToolKind>,
    /// Where it stands.
    pub status: Option<ToolStatus>,
    /// What it produced or proposes, replaced whole.
    pub content: Option<Vec<ToolContent>>,
    /// The files it touches, replaced whole.
    pub locations: Option<Vec<Location>>,
    /// What the agent gave the tool, as compact JSON text: an `execute` command in full, when its
    /// title only sums it up.
    pub raw_input: Option<String>,
    /// What the user may do with it on its own (ACP v2), replaced whole: `None` is unchanged (a
    /// v2 `null` is `Some` of none: nothing allowed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<ToolCapabilities>,
    /// What it produced, appended to its content after `content` (ACP v2
    /// `tool_call_content_chunk`), in order. Never stored: a stored tool call has it in `content`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appended: Vec<ToolContent>,
}

/// Something a tool call shows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolContent {
    /// Text, the agent's words.
    Text(String),
    /// A file changed.
    Diff {
        /// The file, absolute.
        path: PathBuf,
        /// Its text before; `None` for a new file.
        old_text: Option<String>,
        /// Its text after.
        new_text: String,
    },
    /// Files changed, ACP v2's diff: what happened to each, and the changes as a patch when the
    /// agent gave one.
    Changes {
        /// What happened to each file, at least one.
        changes: Vec<FileChange>,
        /// The changes as text, when the agent gave them.
        patch: Option<DiffPatch>,
    },
    /// Another session the tool call works on (a sub-agent it starts or waits for), for display
    /// only: it says nothing of who owns it or what it does. Shown as a link only to a session of
    /// the same tree (the tool call's own, its children…), the agent's id resolved there.
    Session(SessionId),
    /// A terminal of the agent's (ACP v2), by id: shown where the tool call is, its command,
    /// output and exit status told apart ([`Update::Terminal`], [`Update::TerminalOutput`]).
    Terminal(String),
    /// Anything else (images, resources, content of a later version): not shown yet.
    Other,
}

/// What happened to one file of a [`ToolContent::Changes`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileChange {
    /// What happened to it.
    pub operation: FileOperation,
    /// The file, absolute: where it is after a move or a copy.
    pub path: PathBuf,
    /// Where it was before a move, or what it was copied from.
    pub old_path: Option<PathBuf>,
    /// What kind of file (`text`, `binary`, `directory`, `symlink`, or one this version does not
    /// know), when the agent said.
    pub file_type: Option<String>,
    /// Its MIME type, when the agent said.
    pub mime_type: Option<String>,
}

/// What happened to a file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOperation {
    /// Created.
    Add,
    /// Deleted.
    Delete,
    /// Changed.
    Modify,
    /// Moved or renamed.
    Move,
    /// Copied.
    Copy,
    /// One this version does not know, or the agent's own (`_…`), as sent.
    Other(String),
}

/// The changes of a [`ToolContent::Changes`] as text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiffPatch {
    /// Its format: `git_patch` (Git's `--patch` text, absolute paths), or one this version does
    /// not know, as sent.
    pub format: String,
    /// The text.
    pub text: String,
}

/// A file a tool call touches.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Location {
    /// The file, absolute.
    pub path: PathBuf,
    /// The line, from 1.
    pub line: Option<u32>,
}

/// What kind of tool a call uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads files or data.
    Read,
    /// Edits files.
    Edit,
    /// Deletes files.
    Delete,
    /// Moves or renames files.
    Move,
    /// Searches.
    Search,
    /// Runs a command.
    Execute,
    /// Thinks.
    Think,
    /// Fetches from the network.
    Fetch,
    /// Switches the session's mode.
    SwitchMode,
    /// Anything else.
    Other,
}

/// Where a tool call stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    /// Not started.
    Pending,
    /// Running.
    InProgress,
    /// Started, and suspended until something resumes it (ACP v2; v1 never sends it): live, not
    /// running now.
    Paused,
    /// Done.
    Completed,
    /// Failed.
    Failed,
    /// Cancelled: ACP v2 sends it; over v1 the client marks so every unfinished tool call of a
    /// turn it cancels.
    Cancelled,
}

impl ToolStatus {
    /// It ended: completed, failed or cancelled.
    #[must_use]
    pub fn is_final(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// A plan of the agent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    /// A checklist.
    Items(Vec<PlanEntry>),
    /// A Markdown document.
    Markdown {
        /// The Markdown.
        content: String,
        /// The file it is written to, if any.
        path: Option<PathBuf>,
    },
}

/// One step of a checklist.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlanEntry {
    /// What the step is.
    pub content: String,
    /// How much it matters.
    pub priority: PlanPriority,
    /// Where it stands.
    pub status: PlanStatus,
}

/// How much a plan step matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanPriority {
    /// High.
    High,
    /// Medium.
    Medium,
    /// Low.
    Low,
}

/// Where a plan step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    /// Not started.
    Pending,
    /// Being done.
    InProgress,
    /// Done.
    Completed,
}

/// What a session is doing. Over ACP v1 the client infers it: `Running` once a prompt is sent,
/// `Idle` when the prompt is answered. Over ACP v2 the agent tells it (`state_update`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    /// A turn is running.
    Running,
    /// No turn is running.
    Idle {
        /// Why the last turn ended.
        stop_reason: StopReason,
        /// What failed, when the turn ended [`StopReason::Error`] and the agent said.
        error: Option<TurnError>,
    },
    /// The agent waits for the user: a permission request or a question is open during a turn.
    RequiresAction,
    /// Not known.
    Unknown,
}

/// Why a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The agent finished.
    EndTurn,
    /// The turn was cancelled.
    Cancelled,
    /// The agent reached its token limit.
    MaxTokens,
    /// The agent reached its limit of requests in one turn.
    MaxTurnRequests,
    /// The agent refused to go on.
    Refusal,
    /// The turn failed: over ACP v1, the prompt was answered with an error; over ACP v2, the agent
    /// said so.
    Error,
    /// The agent did not say why, or gave a reason this version does not know (ACP v2): nothing is
    /// inferred from it. Over ACP v1, a reason of a later version is `EndTurn`.
    Other,
}

/// What made a turn fail, as the agent said: a JSON-RPC error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnError {
    /// Its code.
    pub code: i64,
    /// What it said.
    pub message: String,
}

/// An agent as configured (`agents.toml`), and whether it can be started here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredAgent {
    /// Its id in `agents.toml`.
    pub id: String,
    /// What the user calls it.
    pub name: String,
    /// Its program, as configured: a name looked up on `PATH`, or a path.
    pub command: String,
    /// Its program was found.
    pub installed: bool,
    /// It is the agent a session starts with when none is chosen.
    pub is_default: bool,
    /// It comes with Gargouille (possibly changed by the user's `agents.toml`).
    pub built_in: bool,
    /// The provider of Gargouille's it reaches its model through (its id in `providers.toml`);
    /// `None`: its own sign-in.
    pub provider: Option<String>,
    /// How many of its sessions run with what it was started with before `agents.toml` last
    /// changed it: they keep the old settings until they are started again.
    pub outdated_sessions: usize,
}

/// What an agent said about itself when it was started, and how it reaches its model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedAgent {
    /// What it said.
    pub report: AgentReport,
    /// How it reaches its model: the provider it was set to (as each time it starts), its own
    /// sign-in, or managed by itself.
    pub access: ModelAccess,
}

/// Who an agent says it is (ACP `agentInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInfo {
    /// Its name, for programs.
    pub name: String,
    /// Its name, for people; `name` when absent.
    pub title: Option<String>,
    /// Its version.
    pub version: String,
}

/// What an agent said about itself when it was initialised.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentReport {
    /// Who it is, when it said.
    pub info: Option<AgentInfo>,
    /// The protocol version negotiated: 2, or 1 ([`AgentReport::deprecated_protocol`]).
    pub protocol_version: u16,
    /// What a prompt may hold beyond text.
    pub prompt: PromptSupport,
    /// What it does with sessions beyond opening them.
    pub sessions: SessionSupport,
    /// How to sign in to it, in its order.
    pub sign_in: Vec<SignInMethod>,
    /// It signs out on request.
    pub sign_out: bool,
    /// Whether it is signed in, and its accounts (ACP `auth/status`, asked right after
    /// initialising), when it advertised `auth.status` over ACP v2; `None` otherwise. Its changes
    /// come as [`Update::SignInStatus`].
    pub sign_in_status: Option<SignInStatus>,
    /// The LLM providers the client may set (ACP `providers/list`, asked right after
    /// initialising), when it advertised `providers` over ACP v2; `None` otherwise.
    pub providers: Option<Vec<AgentProvider>>,
}

impl AgentReport {
    /// The agent speaks ACP v1, which Gargouille supports for now as deprecated: the user can be
    /// told, as new features are v2's only.
    #[must_use]
    pub fn deprecated_protocol(&self) -> bool {
        self.protocol_version < 2
    }
}

/// What a prompt may hold beyond text and resource links.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "one flag per capability, as advertised")]
pub struct PromptSupport {
    /// Images.
    pub image: bool,
    /// Audio.
    pub audio: bool,
    /// Resources embedded whole.
    pub embedded_context: bool,
}

/// What an agent does with sessions beyond opening them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "one flag per capability, as advertised")]
pub struct SessionSupport {
    /// Loads a past session, replaying it (`session/load`; Gargouille does not use it).
    pub load: bool,
    /// Reattaches to a past session (`session/resume`).
    pub resume: bool,
    /// Lists its sessions.
    pub list: bool,
    /// Closes a session on request.
    pub close: bool,
    /// Deletes a session on request.
    pub delete: bool,
    /// Takes a system prompt (`append`) when a session is opened or resumed.
    pub system_prompt: bool,
    /// Takes directories beyond the session's folder when a session is opened or resumed.
    pub additional_directories: bool,
}

/// A way to sign in to an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInMethod {
    /// Its id, as the agent named it.
    pub id: String,
    /// What the agent calls it.
    pub name: String,
    /// What the agent says about it.
    pub description: Option<String>,
    /// Who signs in.
    pub kind: SignInKind,
}

/// Who signs in, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInKind {
    /// The agent itself, when asked (`authenticate`).
    Agent,
    /// The user, running the agent's own program with these arguments and environment in a
    /// terminal. Gargouille never runs it: it tells the user what to run.
    Terminal {
        /// The arguments, after the agent's own.
        args: Vec<String>,
        /// The environment, added to the user's, by name.
        env: Vec<(String, String)>,
    },
    /// A kind this version does not know.
    Other,
}

/// Why an agent could not do what it was asked, explained for the user. A cancelled turn is not
/// one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentFailure {
    /// Its program cannot be found.
    #[error("{command} is not installed")]
    NotInstalled {
        /// The program, as configured.
        command: String,
    },
    /// The user must sign in first (JSON-RPC `-32000`).
    #[error("sign in to the agent first")]
    SignInRequired {
        /// How, as the agent advertised.
        methods: Vec<SignInMethod>,
    },
    /// The agent does not know the session (`-32002`).
    #[error("the agent does not know session {session}")]
    UnknownSession {
        /// The session.
        session: SessionId,
    },
    /// The agent speaks another version of the protocol.
    #[error("the agent speaks no ACP version Gargouille does (2, or 1, deprecated){}", .version.map_or_default(|version| format!(": it answered version {version}")))]
    UnsupportedVersion {
        /// The version it answered with, when known.
        version: Option<u64>,
    },
    /// The agent does not do this: it did not advertise it.
    #[error("the agent does not support {what}")]
    Unsupported {
        /// What it does not do.
        what: String,
    },
    /// The agent could not use the provider it was set to (ACP `providers/set`): its gateway did
    /// not answer, or not as expected, say. The provider is not set.
    #[error("the agent cannot use provider {provider}: {message}")]
    ProviderRefused {
        /// The provider's id.
        provider: String,
        /// The JSON-RPC error code, when the agent answered with one.
        code: Option<i64>,
        /// What it said, a header's value never in it.
        message: String,
    },
    /// The agent's process ended while it was asked something.
    #[error("the agent crashed ({status})")]
    Crashed {
        /// How it ended: `exit status: 3`, `signal: 9`.
        status: String,
        /// The last lines it wrote to its standard error.
        stderr: String,
    },
    /// Anything else.
    #[error("the agent: {message}")]
    Other {
        /// The JSON-RPC error code, when the agent answered with one.
        code: Option<i64>,
        /// What it said.
        message: String,
    },
}
