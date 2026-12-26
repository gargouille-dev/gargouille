//! Gargouille's backend facade, used by the desktop app.
//!
//! The engine owns a tokio runtime, the store and a connector per configured connection. It
//! syncs every feed in the background, answers queries, performs writes, decides what needs the
//! user and tells the frontends what changed. It never depends on gpui.
//!
//! It also runs sessions with coding agents ([`Engine::start_session`]): the agents are
//! configured in `agents.toml` ([`AgentsConfig`]), over Gargouille's own; their failures are
//! explained ([`AgentFailure`]). Sessions and their transcripts are stored, written as the agents'
//! events arrive and published as changes ([`Changed::Session`], [`Changed::Transcript`]: from the
//! first entry changed), like the inbox's: listed ([`Engine::sessions`]), read whole
//! ([`Engine::session`]) or by window ([`Engine::session_window`], tool call bodies apart:
//! [`Engine::tool_call_content`]), resumed, closed, deleted,
//! renamed. On start, sessions that were open are detached: no agent runs for them, and none is
//! started until the user resumes one. What an agent asks the user waits for their answer
//! ([`Engine::answer_permission`], [`Engine::answer_question`]): the engine never answers for
//! them. The config options the user sets ([`Engine::set_config_option`]) are remembered per
//! agent, in the store, and set on its next sessions.
//!
//! A session can work in git: in a worktree of its own or in a clone ([`Engine::worktree`]),
//! snapshotted at the end of each turn and when its background work ends while idle
//! ([`Engine::snapshots`], [`Engine::snapshot_diff`]; each snapshot published as a
//! [`Changed::Snapshot`]), pushed on the user's click with the connection's token, which the agent never gets
//! ([`Engine::push`]); what a turn worked on is offered for linking
//! ([`Engine::session_links`]).
//!
//! The LLM providers are in `providers.toml` ([`ProvidersConfig`]), their keys in the keychain:
//! listed ([`Engine::providers`]), added, edited, removed, and tested per API form
//! ([`Engine::test_provider`], [`Engine::test_new_provider`] for one not saved yet). Gargouille's
//! own model calls go to the model `providers.toml` gives each role ([`Engine::complete`]), every
//! attempt recorded with its cost ([`Engine::llm_spend`]).
//!
//! Every call returns a [`Handle`]: the work runs on the engine's runtime, and the handle can be
//! awaited on any executor (gpui's, a test's), so a UI thread never waits on the network or the
//! database.

mod agents;
mod attention;
mod avatars;
mod briefs;
mod config;
mod details;
mod fetch;
mod git;
mod handle;
mod images;
mod inbox;
mod items;
mod live;
mod login_cli;
mod models;
mod palette;
mod people;
mod providers;
mod review;
mod round;
mod search;
mod sign_in;
mod sources_file;
mod sync;
mod tokens;
mod views;
mod writes;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use gargouille_platform::Programs;

use gargouille_model::SourceIdentity;
use gargouille_model::agent::{
    AgentDeletion, AgentSession, AnswerError, Attachment, AttachmentError, CheckedAgent, ConfigError, ConfigOption,
    ConfigValue, ConfiguredAgent, FirstMessage, PermissionAnswer, PromptContent, PromptError, PromptSupport,
    QuestionAnswer, RequestId, SessionDraft, SessionEvent, SessionKey, SessionSummary, StartOptions, StopReason,
    ToolCallContent, Transcript, TranscriptEntry, Window, Workplace,
};
use gargouille_model::{
    Action, Care, ChangeRange, Changes, Item, ItemKey, ItemLink, NewReviewDraft, ReviewDraft, Timestamp, Verdict,
};
use gargouille_source::{Account, Auth, ConnectionConfig, Connector, Quota, Receipt, SourceKind};
use gargouille_store::Store;
use serde_json::Value;
use tokio::sync::{broadcast, watch};

pub use agents::{
    AGENTS_VERSION, AgentConfig, AgentsConfig, AgentsFile, DETAILS_WAIT, EnvValue, LookedAt, MAX_CONTEXT_BYTES,
    MAX_ITEMS_EMBEDDED, MAX_REVIEW_COMMENTS_BYTES, NewAgent, agent_route, look_at_file, secret_account,
    valid_variable_name,
};
pub use attention::{Attention, Facts, ReviewFacts, Why, attention, care};
pub use briefs::{BriefText, BriefsStatus, ItemBrief, agent_group};
pub use config::{SOURCES_VERSION, SourcesConfig};
pub use gargouille_brief::{Group as BriefGroup, Outcome as BriefOutcome, Rule as BriefRule, Suggested};
pub use gargouille_llm::{
    ApiForm, ApiKey, CallError, Connect, FormTest, HttpConnect, KNOWN, KnownProvider, ModelChoice, Models, NewProvider,
    PROVIDERS_VERSION, Prompt, ProviderConfig, ProviderTest, ProvidersConfig, Role, Schema, SignIn, normalize_url,
};
pub use gargouille_model::Container;
pub use gargouille_model::agent::AgentFailure;
/// Finding the items a text names.
pub use gargouille_source::http::{Fetch, HttpFetch};
pub use gargouille_source::{Found, ReferenceContext, SourceHost};
pub use gargouille_store::{
    Change, CommentFold, Commit, Entity as Changed, LlmCallRow, NewPrice, Origin, OutcomeRow, SearchField, Snippet,
    SpendRow,
};
pub use git::clones::{CLONE_DEPTH, CLONE_FOLDERS, CLONES_FRESH, default_clone_roots};
pub use git::{GitOptions, REPOSITORIES_FRESH};
pub use handle::Handle;
pub use images::{IMAGE_RETRY, Image, ImageFormat, ImageOutcome, ImageProblem, MAX_IMAGE};
pub use inbox::{InboxList, InboxQuery, InboxRow, ItemView};
pub use live::DetailsWatch;
pub use login_cli::{FoundLoginCli, LoginCliError, LoginClis};
pub use palette::{PALETTE_ITEMS, PALETTE_RECENT, PaletteItem, PaletteMatch, PaletteResults};
pub use providers::{ConfiguredProvider, KeyChange};
pub use round::{Round, RoundQuery, SessionWindow};
pub use search::{Filter as SearchFilter, Is as SearchIs, Search, Term as SearchTerm};
pub use sign_in::SignInStarted;
pub use sources_file::{NewConnection, NewFeed, SourcesFile};
pub use tokens::{TokenStore, account};
/// Why receiving a notification or a change failed: missed some (`Lagged`), or the engine stopped.
pub use tokio::sync::broadcast::error::{RecvError, TryRecvError};
pub use views::{
    BoardCard, Display, FeedChoice, GroupBy, ViewChoices, ViewDefinition, ViewId, ViewInfo, ViewQuery, ViewRow,
};

/// Windows' process creation flag: a console program (`git`, a forge's tool) is started without a
/// console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What the engine needs to start.
pub struct EngineOptions {
    /// The database file.
    pub database: PathBuf,
    /// The connections and feeds (`sources.toml`).
    pub sources: SourcesConfig,
    /// The coding agents (`agents.toml`, over Gargouille's own).
    pub agents: AgentsConfig,
    /// `providers.toml`: the LLM providers, read when asked and changed in place.
    pub providers: PathBuf,
    /// How a provider is reached when tested ([`HttpConnect`]; recorded answers in tests).
    pub llm: Arc<dyn Connect>,
    /// The source kinds this build knows (GitHub, GitLab, Jira…).
    pub kinds: Vec<Arc<dyn SourceKind>>,
    /// Where tokens come from, and providers' keys go (the system keychain; a fake in tests).
    pub tokens: Arc<dyn TokenStore>,
    /// How often feeds are polled, at least (sources may ask for longer). Feeds are read once
    /// [`Engine::sync_in_background`] is called, after subscribing: a notification sent before
    /// anyone listens is lost.
    pub poll_interval: Duration,
    /// How Gargouille runs git, and where its clones and sessions' worktrees go.
    pub git: GitOptions,
    /// Where people's pictures are kept (a directory of the cache directory).
    pub avatars: PathBuf,
    /// How a person's picture off every connection's host (the source's avatar host, a CDN), or
    /// an image in a text no connection serves as its attachment, is reached: without
    /// credentials ([`HttpFetch`]; recorded answers in tests).
    pub pictures: Arc<dyn Fetch>,
    /// Where the images in the text shown (descriptions, comments, agents' messages) are kept
    /// (a directory of the cache directory): [`Engine::image`].
    pub images: PathBuf,
    /// Where agents' programs are looked up, and the `PATH` they start with: the user's login
    /// shell's ([`Programs::login_shell`]), shared with the app; a fixed one in tests.
    pub programs: Programs,
}

impl std::fmt::Debug for EngineOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineOptions")
            .field("database", &self.database)
            .field("sources", &self.sources)
            .field("agents", &self.agents)
            .field("providers", &self.providers)
            .field("kinds", &self.kinds.iter().map(|kind| kind.id()).collect::<Vec<_>>())
            .field("poll_interval", &self.poll_interval)
            .field("git", &self.git)
            .field("avatars", &self.avatars)
            .field("images", &self.images)
            .finish_non_exhaustive()
    }
}

/// What can go wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The engine stopped before answering.
    #[error("the engine stopped")]
    Stopped,
    /// The configuration is invalid.
    #[error("configuration: {0}")]
    Config(String),
    /// The database failed.
    #[error(transparent)]
    Store(#[from] gargouille_store::Error),
    /// A source failed.
    #[error(transparent)]
    Source(#[from] gargouille_source::Error),
    /// A connection is unknown, or not connected (yet).
    #[error("connection {0:?} is not connected")]
    NotConnected(String),
    /// No such item in the store.
    #[error("unknown item {0}")]
    UnknownItem(ItemKey),
    /// A view of the user's that cannot be stored or read as it is.
    #[error("view: {0}")]
    View(String),
    /// The secret store failed.
    #[error("secrets: {0}")]
    Secrets(String),
    /// A coding agent failed, as the user is told.
    #[error(transparent)]
    Agent(AgentFailure),
    /// No agent with this id in `agents.toml`.
    #[error("unknown agent {0:?}")]
    UnknownAgent(String),
    /// An agent cannot reach its model through the provider chosen for it (not in
    /// `providers.toml`, the agent not letting Gargouille set one, no API form in common, no answer
    /// in time): its session does not start. Never a key in it.
    #[error("{agent} cannot reach its model through provider {provider:?}: {why}")]
    ProviderUnusable {
        /// The agent's name.
        agent: String,
        /// The provider's id.
        provider: String,
        /// Why.
        why: String,
    },
    /// Agents reach their model through this provider: it is not removed. Choose another way for
    /// them first.
    #[error("provider {provider:?} is how {} reach their model: choose another for them first", .agents.join(", "))]
    ProviderInUse {
        /// The provider's id.
        provider: String,
        /// The agents' names.
        agents: Vec<String>,
    },
    /// No provider with this id in `providers.toml`.
    #[error("unknown provider {0:?}")]
    UnknownProvider(String),
    /// A sign-in in the browser gave no key.
    #[error("{0}")]
    SignIn(String),
    /// No model for this role in `providers.toml`'s `[models]`, nor a default: Gargouille's own
    /// calls for it are off (agent sessions are not).
    #[error("no model for {0}: choose one in providers.toml's [models]")]
    NoModel(Role),
    /// A model call gave no answer. Never a key in it.
    #[error(transparent)]
    Model(CallError),
    /// No such stored session (never started, or deleted).
    #[error("unknown agent {0}")]
    UnknownSession(SessionKey),
    /// The session is stored, but no agent runs for it: resume it first.
    #[error("no agent runs for {0}: resume it first")]
    NotRunning(SessionKey),
    /// The session is a sub-agent's: only its parent's agent drives it. It is never prompted,
    /// closed, resumed or deleted on its own, nor are its config options set; it is cancelled
    /// only with [`Engine::cancel_subagent`].
    #[error("{0} is a sub-agent's: only its parent's agent drives it")]
    Subagent(SessionKey),
    /// The session's agent cannot reattach it (it does not resume sessions, or no longer knows
    /// this one): it stays as history, detached; a new session can continue from it.
    #[error("{session} cannot be resumed: {why}")]
    NotResumable {
        /// The session.
        session: SessionKey,
        /// Why.
        why: AgentFailure,
    },
    /// The session's agent was stopped while it was asked something.
    #[error("the agent stopped")]
    AgentStopped,
    /// No such permission request or question waits: never asked, or closed.
    #[error("no {0} waits for an answer")]
    UnknownRequest(RequestId),
    /// The answer does not fit what was asked, by field: nothing was sent.
    #[error("the answer is refused: {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    InvalidAnswer(Vec<AnswerError>),
    /// The session does not offer this config option, or this value for it: nothing was sent.
    #[error(transparent)]
    InvalidConfigValue(ConfigError),
    /// The prompt is refused: it holds what the session's agent does not take (the blocks are
    /// named), a block ACP does not allow, or more than a prompt may hold. Nothing was sent, nor
    /// stored.
    #[error(transparent)]
    Prompt(#[from] PromptError),
    /// A prompt's attachment is refused: the agent takes nothing it could go as, the file cannot
    /// be read, or it holds more than an attachment may. Nothing was sent, nor stored.
    #[error(transparent)]
    Attachment(#[from] AttachmentError),
    /// Gargouille's git failed (what it said, any token redacted), or is not installed.
    #[error("git: {0}")]
    Git(String),
    /// The session does not work in git: it was started without a worktree.
    #[error("{0} does not work in git")]
    NoWorktree(SessionKey),
    /// Gargouille's git answered more than it reads (a diff over 32 MiB): ended, nothing kept.
    #[error("git: {what} answered more than {limit} bytes")]
    GitTooLarge {
        /// What ran.
        what: String,
        /// The most it reads, in bytes.
        limit: u64,
    },
    /// An image can't be had ([`Engine::image`]). It names neither its URL nor a credential.
    #[error("{why}")]
    Image {
        /// The kind of problem, for the user.
        problem: ImageProblem,
        /// What happened, for the log.
        why: String,
    },
    /// A line comment without text is not kept.
    #[error("a line comment needs a text")]
    EmptyDraft,
    /// A session's first message did not start it ([`Engine::start_with_message`]): why, and the
    /// message, given back. Nothing was left of the session.
    #[error("{}", .0.error)]
    Unsent(Box<Unsent>),
}

/// A session's first message that did not go, and why ([`Error::Unsent`]).
#[derive(Debug)]
pub struct Unsent {
    /// Why.
    pub error: Error,
    /// The message, as it was given.
    pub message: FirstMessage,
}

/// A session its first message started ([`Engine::start_with_message`]), the caller's once
/// kept ([`Started::keep`]). Dropped unkept (its answer came after the caller stopped waiting,
/// say), the session is deleted as [`Engine::delete_session`] does: its agent stopped, the folder
/// or worktree made for it removed.
#[derive(Debug)]
pub struct Started {
    key: SessionKey,
    turn: Handle<StopReason>,
    claim: Claim,
}

impl Started {
    /// Its key.
    #[must_use]
    pub fn key(&self) -> SessionKey {
        self.key
    }

    /// Keeps it: its key, and its first turn, which resolves when it ends, as [`Engine::prompt`]
    /// does. It is listed from now on (its row's `starting` cleared, the change published).
    pub fn keep(self) -> (SessionKey, Handle<StopReason>) {
        let Self { key, turn, mut claim } = self;
        claim.keep();
        (key, turn)
    }
}

/// A session started for a caller that may not keep it: deleted when dropped armed.
struct Claim {
    armed: Option<(std::sync::Weak<Shared>, tokio::runtime::Handle, SessionKey)>,
}

impl Claim {
    /// Session `key`, deleted on drop until disarmed. Within the engine's runtime.
    fn new(shared: &Arc<Shared>, key: SessionKey) -> Self {
        Self {
            armed: Some((Arc::downgrade(shared), tokio::runtime::Handle::current(), key)),
        }
    }

    /// Kept: listed from now on; nothing happens on drop.
    fn keep(&mut self) {
        let Some((shared, runtime, key)) = self.armed.take() else {
            return;
        };
        let Some(shared) = shared.upgrade() else { return };
        runtime.spawn(async move {
            if let Err(error) = agents::written(&shared, move |w| w.kept(key)).await {
                tracing::warn!(%key, "cannot list a session kept: {error}");
            }
        });
    }
}

impl std::fmt::Debug for Claim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Claim").field("armed", &self.armed.is_some()).finish()
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let Some((shared, runtime, key)) = self.armed.take() else {
            return;
        };
        // The engine gone, nothing is left to delete it from.
        let Some(shared) = shared.upgrade() else { return };
        runtime.spawn(async move {
            if let Err(error) = agents::delete(shared, key).await {
                tracing::warn!(%key, "cannot remove a session nobody kept: {error}");
            }
        });
    }
}

impl From<gargouille_agent::Error> for Error {
    fn from(error: gargouille_agent::Error) -> Self {
        match error {
            gargouille_agent::Error::Failure(failure) => Self::Agent(failure),
            gargouille_agent::Error::Stopped => Self::AgentStopped,
            gargouille_agent::Error::Kill(error) => Self::Agent(AgentFailure::Other {
                code: None,
                message: format!("cannot stop the agent: {error}"),
            }),
            gargouille_agent::Error::UnknownRequest(id) => Self::UnknownRequest(id),
            gargouille_agent::Error::Answer(problems) => Self::InvalidAnswer(problems),
            gargouille_agent::Error::Config(error) => Self::InvalidConfigValue(error),
            gargouille_agent::Error::Prompt(error) => Self::Prompt(error),
        }
    }
}

/// An engine result.
pub type Result<T> = std::result::Result<T, Error>;

/// Something that needs the user now: a new "needs me" item. Told once per item version.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    /// The item.
    pub key: ItemKey,
    /// Its title (untrusted).
    pub title: String,
    /// Its page.
    pub url: String,
}

/// Where syncing stands: what the status bar and diagnostics show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// Every connection was tried (connected or failed).
    pub ready: bool,
    /// Per connection.
    pub connections: BTreeMap<String, ConnectionStatus>,
    /// Per feed.
    pub feeds: BTreeMap<String, FeedStatus>,
    /// The briefs being written by a model, and those it failed.
    pub briefs: BriefsStatus,
}

/// A connection's state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConnectionStatus {
    /// Connected (tokens read, connector built).
    pub connected: bool,
    /// The last quota a response reported.
    pub quota: Option<Quota>,
    /// Since when it cannot be reached.
    pub offline_since: Option<Timestamp>,
    /// What went wrong last.
    pub error: Option<String>,
}

/// A feed's state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedStatus {
    /// Its name for the user: the one it was given, or its id.
    pub name: String,
    /// Being read right now.
    pub syncing: bool,
    /// How far the read is, while it reads, when the source tells: `done` of `total` steps
    /// (subjects read, pages).
    pub progress: Option<(u32, u32)>,
    /// How many times it was read since the engine started, successfully or not.
    pub polls: u64,
    /// When it was last read.
    pub last_poll_at: Option<Timestamp>,
    /// When it will be read next.
    pub next_poll_at: Option<Timestamp>,
    /// What went wrong last.
    pub error: Option<String>,
    /// Since when its reads cannot reach its connection, while they cannot.
    pub offline_since: Option<Timestamp>,
}

/// The engine. Dropping it stops its runtime and every sync.
pub struct Engine {
    shared: Arc<Shared>,
    /// Taken on drop, to shut down without waiting.
    runtime: Option<tokio::runtime::Runtime>,
    /// Who waits for it to be dropped ([`Engine::released`]): told as the senders drop with it.
    released: std::sync::Mutex<Vec<futures::channel::oneshot::Sender<()>>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("status", &*self.shared.status.borrow())
            .finish_non_exhaustive()
    }
}

pub(crate) struct Shared {
    store: Arc<Store>,
    /// The source kinds this build knows.
    kinds: Vec<Arc<dyn SourceKind>>,
    sources: SourcesConfig,
    /// The feeds of the connections' default views the engine added to `sources`, by id.
    default_views: HashMap<String, &'static gargouille_source::DefaultView>,
    /// The agents, replaced whole when `agents.toml` changes ([`Engine::set_agents`]): a running
    /// session keeps what it started with.
    agents: RwLock<Arc<AgentsConfig>>,
    /// Where agents' programs are looked up, and the `PATH` they start with.
    programs: Programs,
    /// Each agent's secrets' revision, bumped when one of their values is written: a session
    /// started before uses the old value.
    secret_revisions: std::sync::Mutex<HashMap<String, u64>>,
    /// `providers.toml`.
    providers: PathBuf,
    /// How providers are reached when tested.
    llm: Arc<dyn Connect>,
    /// Where tokens are read and providers' keys written.
    tokens: Arc<dyn TokenStore>,
    /// Held while `providers.toml` and the keychain change together.
    providers_lock: tokio::sync::Mutex<()>,
    /// Each provider's revision, bumped by every change to it.
    provider_revisions: std::sync::Mutex<HashMap<String, u64>>,
    connectors: RwLock<HashMap<String, Arc<dyn Connector>>>,
    changes: broadcast::Sender<Commit>,
    notifications: broadcast::Sender<Notification>,
    agent_events: broadcast::Sender<SessionEvent>,
    sessions: agents::Sessions,
    /// What agents tell about stored sessions, written in order.
    transcripts: agents::Queue,
    /// What the user did on items, queued for their sessions apart from a prompt's start.
    telling: agents::Telling,
    /// Sessions working in git: Gargouille's git, the tokens it uses, a lock per session.
    git: git::Worktrees,
    status: watch::Sender<Status>,
    /// Bumped by `sync_now`; each feed loop watches it, so a request made while a feed is being
    /// read is not lost.
    wake: watch::Sender<u64>,
    poll_interval: Duration,
    /// What looks wrong in `sources.toml` without stopping it from loading.
    config_warnings: Vec<String>,
    /// The feeds are read in the background.
    background: std::sync::atomic::AtomicBool,
    /// The background reads of details: what was read when.
    details: details::Schedule,
    /// The details reads in flight: who asks for one joins it.
    details_reads: details::Reads,
    /// People's pictures, kept on disk.
    avatars: avatars::Avatars,
    /// The images in the text shown, kept in memory and on disk.
    images: images::Images,
    /// The items shown, whose running checks are read again.
    live: Arc<live::Watches>,
    /// Who each connection's read token belongs to, once asked (the user's own items, for the
    /// rules); kept in memory only: an account name is never written down.
    logins: details::Logins,
    /// Wakes the background reads of details: a feed was read.
    details_wake: tokio::sync::Notify,
    /// Held by a round of briefs: rounds started together run one after the other.
    briefs_round: tokio::sync::Mutex<()>,
    /// Wakes the background briefs: a round of details ended, an item was opened.
    briefs_wake: tokio::sync::Notify,
    /// The item the round of briefs takes next (the one running, or the next one): the one just
    /// opened.
    briefs_first: std::sync::Mutex<Option<ItemKey>>,
    /// The items whose brief failed, asked again by the next round ([`Engine::retry_briefs`]).
    briefs_retry: std::sync::Mutex<std::collections::HashSet<ItemKey>>,
    /// Wakes the round of briefs running: an item was opened, or new ones may be due.
    briefs_nudge: tokio::sync::Notify,
    /// A round of details ended since the round of briefs running looked at the inbox.
    briefs_stale: std::sync::atomic::AtomicBool,
    /// Items updated before this were known before the engine started: no notification for them.
    /// A few minutes before the start: forges stamp to the second, and their clock and ours differ.
    started_at: Timestamp,
    /// Held by a feed's read from looking at its connection's other feeds until the connection's
    /// state is stored and told, by connection: the store and the status say the same.
    connection_locks: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Items read by their key: what is being read, what was not found lately.
    fetches: fetch::Fetches,
    /// Tests only: a feed read fine stops here before it stores its outcome, says it did, and
    /// waits to be let go on.
    #[cfg(test)]
    hold_store_poll: std::sync::Mutex<Option<sync::Hold>>,
}

impl Shared {
    /// The agents, as `agents.toml` says now.
    fn agents(&self) -> Arc<AgentsConfig> {
        Arc::clone(&self.agents.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Agent `id`'s secrets' revision.
    fn secret_revision(&self, id: &str) -> u64 {
        self.secret_revisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .copied()
            .unwrap_or_default()
    }

    /// Tells the frontends what the agents' list says changed: `agents.toml`, a session on old
    /// settings started or ended.
    async fn agents_changed(&self) {
        self.publish_unrecorded(Changed::Agents, String::new()).await;
    }

    /// The lock of `connection`'s state ([`Shared`]'s `connection_locks`).
    fn connection_lock(&self, connection: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.connection_locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(connection.to_owned())
                .or_default(),
        )
    }

    /// The connections connected, those of `home`'s kind and host first, in `sources.toml`'s
    /// order: the first whose attachment an image is reads it ([`Engine::image`]).
    fn attachment_connectors(&self, home: Option<&ItemKey>) -> Vec<(String, Arc<dyn Connector>)> {
        let connectors = self.connectors.read().unwrap_or_else(PoisonError::into_inner);
        let of_home = |connection: &&gargouille_source::ConnectionConfig| {
            home.is_some_and(|home| {
                connection.kind == home.kind() && connection_host(&connection.url).as_deref() == Some(home.host())
            })
        };
        let (first, rest): (Vec<_>, Vec<_>) = self.sources.connections.iter().partition(of_home);
        first
            .into_iter()
            .chain(rest)
            .filter_map(|connection| Some((connection.id.clone(), connectors.get(&connection.id).cloned()?)))
            .collect()
    }

    fn connector(&self, connection: &str) -> Result<Arc<dyn Connector>> {
        self.connectors
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(connection)
            .cloned()
            .ok_or_else(|| Error::NotConnected(connection.to_owned()))
    }

    /// Runs a database call on the blocking pool.
    async fn store<T: Send + 'static>(
        &self,
        call: impl FnOnce(&Store) -> gargouille_store::Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || call(&store))
            .await
            .map_err(|_| Error::Stopped)?
            .map_err(Error::from)
    }

    /// What kind of feed `feed` is, as its connection's kind declares it; `None` when its
    /// connection or the kind is not known.
    fn feed_kind(&self, feed: &gargouille_source::FeedConfig) -> Option<&'static gargouille_source::FeedKind> {
        let connection = self
            .sources
            .connections
            .iter()
            .find(|connection| connection.id == feed.connection)?;
        let kind = self.kinds.iter().find(|kind| kind.id() == connection.kind)?;
        kind.feed_kinds().iter().find(|known| known.id == feed.kind)
    }

    /// The default view `feed` reads, when the engine created it for its connection
    /// ([`SourcesConfig::add_default_views`]).
    fn default_view(&self, feed: &gargouille_source::FeedConfig) -> Option<&'static gargouille_source::DefaultView> {
        self.default_views.get(&feed.id).copied()
    }

    /// The ids of the event feeds ([`FeedKind::event`](gargouille_source::FeedKind::event)):
    /// those whose items reach the inbox, the tray, notifications and briefs.
    fn event_feeds(&self) -> std::collections::HashSet<String> {
        self.sources
            .feeds
            .iter()
            .filter(|feed| self.feed_kind(feed).is_some_and(|kind| kind.event))
            .map(|feed| feed.id.clone())
            .collect()
    }

    /// The configured connections' hosts, by kind: where a text's references may point.
    fn source_hosts(&self) -> Vec<SourceHost> {
        self.connection_hosts().map(|(_, host)| host).collect()
    }

    /// Each connection's id, kind and host, in `sources.toml`'s order.
    fn connection_hosts(&self) -> impl Iterator<Item = (String, SourceHost)> {
        self.sources.connections.iter().filter_map(|connection| {
            let host = SourceHost {
                kind: connection.kind.clone(),
                host: connection_host(&connection.url)?,
            };
            Some((connection.id.clone(), host))
        })
    }

    /// `connection`'s read token belongs to `login`: the user's own items are known by it. A new
    /// one is told as a change of the connection, so that lists apply the rules again.
    async fn learned_login(&self, connection: &str, login: &str) {
        if self.logins.learn(connection, login) {
            self.publish_unrecorded(Changed::Connection, connection.to_owned())
                .await;
        }
    }

    /// Tells the frontends `entity` `key` changed with nothing written to the store (a file, a
    /// git ref, a login learned): a change at the store's current revision.
    async fn publish_unrecorded(&self, entity: Changed, key: String) {
        self.publish_unrecorded_all(entity, vec![key]).await;
    }

    /// The same, for each of `keys`, in one commit; nothing when there are none.
    async fn publish_unrecorded_all(&self, entity: Changed, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        match self.store(|store| store.read(|r| r.revision())).await {
            Ok(revision) => self.publish(Commit {
                revision,
                changes: keys
                    .into_iter()
                    .map(|key| Change {
                        entity,
                        key,
                        from_seq: None,
                    })
                    .collect(),
            }),
            Err(error) => tracing::warn!("cannot read the store's revision: {error}"),
        }
    }

    /// Tells the frontends what a commit changed (nobody listening is fine).
    fn publish(&self, commit: Commit) {
        if !commit.changes.is_empty() {
            let _ = self.changes.send(commit);
        }
    }
}

impl Engine {
    /// Opens the database and starts the engine. Tokens, connections and syncs start in the
    /// background: this returns at once.
    ///
    /// # Errors
    ///
    /// When the runtime cannot start or the database cannot be opened.
    pub fn start(options: EngineOptions) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("gargouille-engine")
            .enable_all()
            .build()
            .map_err(|error| Error::Config(format!("cannot start the runtime: {error}")))?;
        let store = Arc::new(Store::open(&options.database)?);
        // No agent runs yet: the sessions that were open are history until resumed.
        store.write(|w| w.detach_open_sessions(Timestamp::now()))?;
        let changes = broadcast::channel(256).0;
        let (transcripts, writer) = agents::Queue::new(Arc::clone(&store), broadcast::Sender::clone(&changes));
        runtime.spawn(writer);
        let mut config_warnings = options.sources.warnings.clone();
        config_warnings.extend(options.sources.unknown_options(&options.kinds));
        config_warnings.extend(options.agents.warnings.iter().cloned());
        config_warnings.extend(ProvidersConfig::load(&options.providers)?.warnings);
        for warning in &config_warnings {
            tracing::warn!("{warning}");
        }
        let mut sources = options.sources;
        let default_views = sources.add_default_views(&options.kinds);
        let shared = Arc::new(Shared {
            store,
            sources,
            default_views,
            agents: RwLock::new(Arc::new(options.agents)),
            programs: options.programs,
            secret_revisions: std::sync::Mutex::default(),
            providers: options.providers,
            llm: options.llm,
            tokens: Arc::clone(&options.tokens),
            providers_lock: tokio::sync::Mutex::new(()),
            provider_revisions: std::sync::Mutex::new(HashMap::new()),
            connectors: RwLock::new(HashMap::new()),
            logins: details::Logins::default(),
            live: Arc::default(),
            changes,
            notifications: broadcast::channel(64).0,
            agent_events: agents::channel(),
            sessions: agents::Sessions::default(),
            transcripts,
            telling: agents::Telling::default(),
            git: git::Worktrees::new(options.git),
            status: watch::channel(Status::default()).0,
            wake: watch::channel(0).0,
            poll_interval: options.poll_interval,
            background: std::sync::atomic::AtomicBool::new(false),
            details: details::Schedule::default(),
            details_reads: details::Reads::default(),
            images: images::Images::new(options.images, Arc::clone(&options.pictures)),
            avatars: avatars::Avatars::new(options.avatars, options.pictures),
            details_wake: tokio::sync::Notify::new(),
            briefs_round: tokio::sync::Mutex::new(()),
            briefs_wake: tokio::sync::Notify::new(),
            briefs_first: std::sync::Mutex::new(None),
            briefs_retry: std::sync::Mutex::new(std::collections::HashSet::new()),
            briefs_nudge: tokio::sync::Notify::new(),
            briefs_stale: std::sync::atomic::AtomicBool::new(false),
            started_at: Timestamp(Timestamp::now().0 - NOTIFY_GRACE_MS),
            connection_locks: std::sync::Mutex::default(),
            fetches: fetch::Fetches::default(),
            #[cfg(test)]
            hold_store_poll: std::sync::Mutex::default(),
            config_warnings,
            kinds: options.kinds.clone(),
        });
        // The sessions left starting (the app quit while they started) go, with what was made
        // for them.
        runtime.spawn(agents::delete_left_starting(Arc::clone(&shared)));
        runtime.spawn(sync::start(Arc::clone(&shared), options.kinds, options.tokens));
        runtime.spawn(avatars::run_lists(Arc::clone(&shared)));
        // The images of a connection removed go with it.
        let tidied = Arc::clone(&shared);
        runtime.spawn(async move {
            let connections = tidied
                .sources
                .connections
                .iter()
                .map(|connection| connection.id.clone())
                .collect();
            tidied.images.tidy(connections).await;
        });
        Ok(Self {
            shared,
            runtime: Some(runtime),
            released: std::sync::Mutex::default(),
        })
    }

    /// Resolves once this engine is dropped, every holder having let go of it, on any executor; it
    /// holds nothing of the engine. Dropped means its handle: the agents' queued transcripts are
    /// written and its runtime is told to stop, but work in flight on the runtime's blocking
    /// threads (a store call, say) may still finish after, and an agent's process ends as its task
    /// is dropped with the runtime's workers.
    pub fn released(&self) -> impl std::future::Future<Output = ()> + Send + use<> {
        let (sender, receiver) = futures::channel::oneshot::channel();
        self.released
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(sender);
        async move {
            // Never sent to: the sender dropped with the engine is the signal.
            let _ = receiver.await;
        }
    }

    fn spawn<T: Send + 'static>(
        &self,
        work: impl FnOnce(Arc<Shared>) -> futures::future::BoxFuture<'static, Result<T>>,
    ) -> Handle<T> {
        Handle::spawn(self.runtime().handle(), work(Arc::clone(&self.shared)))
    }

    /// The engine's runtime.
    fn runtime(&self) -> &tokio::runtime::Runtime {
        self.runtime.as_ref().expect("the runtime lives until drop")
    }

    /// How each known source's items are shown.
    pub fn identities(&self) -> Vec<SourceIdentity> {
        self.shared.kinds.iter().map(|kind| kind.identity()).collect()
    }

    /// How the source of connection `id` is shown; none when `sources.toml` has no such
    /// connection, or its kind is not of this build.
    #[must_use]
    pub fn connection_identity(&self, id: &str) -> Option<SourceIdentity> {
        let connection = self.connections().iter().find(|connection| connection.id == id)?;
        self.identity(&connection.kind)
    }

    /// How the source of kind `kind` is shown; none when this build has no such kind.
    #[must_use]
    pub fn identity(&self, kind: &str) -> Option<SourceIdentity> {
        let kind = self.shared.kinds.iter().find(|known| known.id() == kind)?;
        Some(kind.identity())
    }

    /// The connections this engine runs on, in `sources.toml`'s order as it was read.
    #[must_use]
    pub fn connections(&self) -> &[ConnectionConfig] {
        &self.shared.sources.connections
    }

    /// The items `text` names, read in `context`: each source finds its own
    /// ([`gargouille_source::find_references`]).
    pub fn find_references(&self, text: &str, context: &ReferenceContext) -> Vec<Found> {
        gargouille_source::find_references(&self.shared.kinds, text, context)
    }

    /// The item `url` links to and what it points at there (a comment, a file…), as its source
    /// reads it ([`SourceKind::parse_link`]); `None` for a link to no source's item.
    #[must_use]
    pub fn link(&self, url: &str) -> Option<ItemLink> {
        gargouille_source::parse_link(&self.shared.kinds, url)
    }

    /// Whether `link`, to a comment, may be to one on the code, as its source says
    /// ([`SourceKind::may_be_on_code`]).
    #[must_use]
    pub fn may_be_on_code(&self, link: &ItemLink) -> bool {
        self.source_kind(&link.key)
            .is_some_and(|kind| kind.may_be_on_code(link))
    }

    /// The anchor the links to `item`, a change, give its file at `path`
    /// ([`SourceKind::file_anchor`]): what [`LinkTarget::File`](gargouille_model::LinkTarget::File)
    /// holds. `None` when its source's links name no file.
    #[must_use]
    pub fn file_anchor(&self, item: &ItemKey, path: &str) -> Option<String> {
        self.source_kind(item)?.file_anchor(path)
    }

    /// The kind `item` is of.
    fn source_kind(&self, item: &ItemKey) -> Option<&Arc<dyn SourceKind>> {
        self.shared.kinds.iter().find(|kind| kind.id() == item.kind())
    }

    /// How `key` is written where it is shown and in a text an agent reads (`acme/widget#12`,
    /// `group/app!34`, `KEY-7`): as its source writes it ([`gargouille_source::reference`]), so
    /// [`find_references`](Self::find_references) reads it back.
    #[must_use]
    pub fn reference(&self, key: &ItemKey) -> String {
        gargouille_source::reference(&self.shared.kinds, key)
    }

    /// Where the bare references of a session started with `items` (the one it is about, those
    /// linked from the start), working in `repository` (a connection's id, its path there), would
    /// be read ([`SessionWindow::home`]): the only repository among them.
    #[must_use]
    pub fn home_of<'a>(
        &self,
        items: impl IntoIterator<Item = &'a ItemKey>,
        repository: Option<(&str, &str)>,
    ) -> Option<Container> {
        let hosts = self.shared.connection_hosts().collect();
        let works_in = repository.and_then(|(connection, path)| agents::home::repository(&hosts, connection, path));
        agents::home::only(items, works_in)
    }

    /// What texts are read against: the configured connections' hosts, the containers of the
    /// items known, and `home`, where their bare references are read.
    pub fn reference_context(&self, home: Option<Container>) -> Handle<ReferenceContext> {
        self.spawn(move |shared| Box::pin(async move { round::context(&shared, home).await }))
    }

    /// Everything `query` asks for, read from one state of the store: what a frontend shows,
    /// read again at each batch of changes, never part of one write and not the rest (#675).
    pub fn round(&self, query: RoundQuery) -> Handle<Round> {
        self.spawn(move |shared| Box::pin(async move { round::read(&shared, query).await }))
    }

    /// The inbox: the event feeds' entries merged per item, with the care the rules give them. A
    /// list feed's items are in views only ([`FeedKind::event`](gargouille_source::FeedKind::event)).
    /// With briefs on, an item the rules say needs the user is listed once its brief placed it
    /// (#583): until then it is only counted ([`InboxList::sorting`]).
    pub fn inbox(&self, query: InboxQuery) -> Handle<InboxList> {
        self.spawn(move |shared| Box::pin(async move { round::inbox(&shared, query).await }))
    }

    /// The views, with how many items each keeps: the built-in ones, then each list feed's, a
    /// board's too ([`ViewId`]).
    pub fn views(&self) -> Handle<Vec<ViewInfo>> {
        self.spawn(move |shared| Box::pin(async move { round::views(&shared).await }))
    }

    /// What view `id` keeps, in its order; a list's items, a board's cards with their columns.
    pub fn view(&self, id: ViewId) -> Handle<Vec<ViewRow>> {
        self.spawn(move |shared| Box::pin(async move { round::view(&shared, id).await }))
    }

    /// What `definition` would keep now, before it is stored (the dialog making a view says how
    /// many items it would have).
    pub fn preview_view(&self, definition: ViewDefinition) -> Handle<Vec<ViewRow>> {
        self.spawn(move |shared| Box::pin(async move { views::preview(&shared, &definition).await }))
    }

    /// What a view's filters can choose from: the feeds configured, what the feeds hold now.
    pub fn view_choices(&self) -> Handle<ViewChoices> {
        self.spawn(move |shared| Box::pin(async move { views::choices(&shared).await }))
    }

    /// Stores `definition` as a view of the user's ([`ViewId::Saved`]); the change is published.
    /// A name or a group made of nothing is refused.
    pub fn add_view(&self, definition: ViewDefinition) -> Handle<ViewId> {
        self.spawn(move |shared| Box::pin(async move { views::add(&shared, &definition).await }))
    }

    /// Makes view `id` of the user's `definition` (renamed, moved, filtered anew); false when
    /// it is gone. Refused as [`Engine::add_view`] refuses.
    pub fn edit_view(&self, id: i64, definition: ViewDefinition) -> Handle<bool> {
        self.spawn(move |shared| Box::pin(async move { views::edit(&shared, id, &definition).await }))
    }

    /// Deletes view `id` of the user's; false when it was gone.
    pub fn delete_view(&self, id: i64) -> Handle<bool> {
        self.spawn(move |shared| Box::pin(async move { views::delete(&shared, id).await }))
    }

    /// Whether a connection is configured for `key`'s source and host, reached now or not: without
    /// one, nothing keeps the item current any more.
    #[must_use]
    pub fn has_connection_for(&self, key: &ItemKey) -> bool {
        fetch::connections_of(&self.shared, key).next().is_some()
    }

    /// Item `key`: stored, or read from its source by its key and stored, for what names an item
    /// no feed brought (a linked item, a reference, a pasted link). It joins no feed, so no inbox
    /// group; the change is published. `None` when no connection reads it, its source does not
    /// have it, or it is not read now: being read, not found lately, its connection's quota spent
    /// or unreachable (see the `fetch` module's bounds).
    pub fn fetch_item(&self, key: ItemKey) -> Handle<Option<Item>> {
        self.spawn(move |shared| Box::pin(async move { fetch::item(&shared, key).await }))
    }

    /// Item `key` as the user asked for it (a pasted link opened in the palette): stored, or read
    /// from its source and stored, as [`Engine::fetch_item`] reads, but asked whatever failed or
    /// was not found lately, and joining a read of the same key in flight rather than refused by
    /// it. `None` when no connection reads it, its source does not have it, or its connection's
    /// quota is spent or it is unreachable now.
    pub fn read_item(&self, key: ItemKey) -> Handle<Option<Item>> {
        self.spawn(move |shared| Box::pin(async move { fetch::item_asked(&shared, key).await }))
    }

    /// The command palette's search over items, `text` as typed or pasted (#686), the best first
    /// and [`PALETTE_ITEMS`] at most:
    ///
    /// - a link (`https://github.com/acme/widget/pull/12`), as a source kind reads it
    ///   ([`SourceKind::parse_link`]), gives its item alone when it is stored; when it is not, the
    ///   link alone ([`PaletteResults::link`], which has it either way), nothing read:
    ///   [`Engine::fetch_item`] reads the item when the user opens it;
    /// - nothing typed (blanks), the items the user opened lately ([`Engine::item_opened`]), the
    ///   latest first and [`PALETTE_RECENT`] at most, kept across restarts;
    /// - otherwise, the stored items whose reference, as their source writes it, is the text
    ///   (`acme/widget#12`, `!88`, `KEY-12`, whatever the case; a bare `#12` of any repository)
    ///   come first, then those the full-text index finds ([`gargouille_store::Reader::search_text`]):
    ///   each with the field it matched in (title, description, a comment…) and a snippet.
    ///
    /// It reads the store only, never a source, so it may run at every key typed: what is not
    /// stored is searched at its source with [`Engine::forge_search`], when the user asks. The store part is
    /// a round's ([`RoundQuery::palette`]): one state of the store.
    pub fn palette_search(&self, text: String) -> Handle<PaletteResults> {
        self.spawn(move |shared| Box::pin(async move { palette::search(&shared, text).await }))
    }

    /// The user opened item `key` (a tab shows it): kept, user data, so the palette lists it
    /// among the items opened lately ([`Engine::palette_search`] with nothing typed). Nothing is
    /// published: no list shows it, and the palette reads it as it opens.
    pub fn item_opened(&self, key: ItemKey) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let now = Timestamp::now();
                let ((), _unpublished) = shared
                    .store(move |store| store.write(|w| w.mark_opened(&key, now)))
                    .await?;
                Ok(())
            })
        })
    }

    /// Searches `connection`'s source for `text`, in the source's own syntax
    /// ([`Lookup::Search`](gargouille_source::Lookup::Search)): only when called, never while the
    /// user types; a blank `text` asks nothing. What it finds is stored (in no feed, as [`Engine::fetch_item`] stores) and the
    /// change published, so it opens like any stored item and the palette finds it next. Refused
    /// without asking while the connection's quota is spent or it cannot be reached
    /// ([`gargouille_source::Error::RateLimited`], [`gargouille_source::Error::Unreachable`]);
    /// a rate limit met passes the connection by until it resets.
    pub fn forge_search(&self, connection: String, text: String) -> Handle<Vec<Item>> {
        self.spawn(move |shared| Box::pin(async move { palette::forge_search(&shared, connection, text).await }))
    }

    /// People who can be mentioned in a comment on `item` whose handle or name matches `text`
    /// ([`Connector::people`]), read from its source through the first connection of its kind and
    /// host that may be asked; a blank `text` asks nothing. Nothing is stored.
    ///
    /// Asked as the user types (the caller waits between keys, and drops the handle of a text
    /// typed past): they go one at a time per connection, never taking an item read's slot; one
    /// whose handle is dropped stops at once, waiting its turn (never asked) or asking (its
    /// request dropped). A rate limit met passes that connection's people searches by until it
    /// resets, their own limit: a search's ([`Engine::forge_search`]) is apart.
    pub fn people(&self, item: ItemKey, text: String) -> Handle<Vec<gargouille_source::Person>> {
        let (answer, handle) = Handle::pair();
        let shared = Arc::clone(&self.shared);
        self.runtime()
            .spawn(async move { people::answer(&shared, item, text, answer).await });
        handle
    }

    /// Someone item `key`'s source names `login` in its discussion, as a comment mentions them
    /// ([`SourceKind::person`]); `None` when its kind cannot mention a login there. Never reads
    /// a source.
    #[must_use]
    pub fn known_person(&self, key: &ItemKey, login: &str) -> Option<gargouille_source::Person> {
        self.shared
            .kinds
            .iter()
            .find(|kind| kind.id() == key.kind())?
            .person(login)
    }

    /// The stored items among `keys`, in their order, feeds' or fetched; never reads a source.
    pub fn stored_items(&self, keys: Vec<ItemKey>) -> Handle<Vec<Item>> {
        self.spawn(move |shared| Box::pin(async move { round::stored_items(&shared, keys).await }))
    }

    /// One item as the item panel shows it: its row, its cached details, its actions. An item no
    /// feed lists ([`Engine::fetch_item`]) has a row of its own, in no feed.
    pub fn item(&self, key: ItemKey) -> Handle<Option<ItemView>> {
        self.spawn(move |shared| Box::pin(async move { round::item(&shared, key).await }))
    }

    /// Watches `key` while the returned guard is held (a panel shows it): its running checks are
    /// read again as often as its kind says, and stored, until a while after the last guard
    /// goes. One watcher per item, however many panels show it.
    ///
    /// # Panics
    ///
    /// Never: the runtime lives as long as the engine.
    pub fn watch_details(&self, key: ItemKey) -> DetailsWatch {
        let runtime = self.runtime.as_ref().expect("the runtime lives until drop");
        live::watch(&self.shared, runtime.handle(), key)
    }

    /// Whether a panel shows `key` ([`watch_details`](Self::watch_details)).
    #[must_use]
    pub fn watching(&self, key: &ItemKey) -> bool {
        self.shared.live.watching(key)
    }

    /// Reads `key`'s details from its source and stores them; a change is published when they
    /// differ from the cached ones. The open items that need the user are also read in the
    /// background, on each sync round they changed (see [`Connector::reads_in_background`]); the briefs due are
    /// written after.
    pub fn refresh_details(&self, key: ItemKey) -> Handle<()> {
        self.spawn(move |shared| Box::pin(refresh_opened(shared, key)))
    }

    /// [`refresh_details`](Self::refresh_details) when `key`'s details are stale (read at
    /// another version of the item, or never) or older than `freshness` allows; otherwise
    /// nothing is sent. An item shown asks so (#926). Logs its own failure: who asks may drop
    /// the handle.
    pub fn refresh_details_if(&self, key: ItemKey, freshness: Freshness) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let refreshed = refresh_details_if(shared, key, freshness).await;
                match &refreshed {
                    Ok(()) => {}
                    // Out of reach or out of quota: it passes, and the next show asks again.
                    Err(
                        error @ Error::Source(
                            gargouille_source::Error::Unreachable(_) | gargouille_source::Error::RateLimited { .. },
                        ),
                    ) => tracing::info!("cannot read an item's details again: {error}"),
                    Err(error) => tracing::warn!("cannot read an item's details again: {error}"),
                }
                refreshed
            })
        })
    }

    /// Reads `keys` again from their sources, conditionally on what each one's previous read
    /// gave ([`Connector::item`]): the stored ones only, each once, the newest first, a few at
    /// most of each connection; connections whose quota is spent or low are left alone. What changed is stored and
    /// published. A session's linked items are read so when its turn ends.
    pub fn refresh_items(&self, keys: Vec<ItemKey>) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                items::refresh(&shared, None, keys).await;
                Ok(())
            })
        })
    }

    /// Writes again the briefs the model failed to write ([`BriefsStatus::failed`]), in a round
    /// of their own; resolves once it ended.
    pub fn retry_briefs(&self) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                briefs::retry(&shared).await;
                Ok(())
            })
        })
    }

    /// Resolves once every connection was tried: connected, or its error is in [`Engine::status`].
    pub fn ready(&self) -> Handle<()> {
        self.spawn(|shared| Box::pin(async move { ready(&shared).await }))
    }

    /// Who `connection`'s tokens belong to and what each may do, asked to the source (the "test"
    /// of a connection): its read token through its connector, and its write token, when one is
    /// stored, through a connector given it alone (read from the keychain now, dropped after).
    pub fn account(&self, connection: String) -> Handle<ConnectionCheck> {
        self.spawn(move |shared| {
            Box::pin(async move {
                ready(&shared).await?;
                let read = shared.connector(&connection)?.account().await?;
                shared.learned_login(&connection, &read.login).await;
                let write = check_write_token(&shared, &connection)
                    .await
                    .map(|checked| checked.map_err(|error| error.to_string()));
                let unreadable = read
                    .cannot_read
                    .iter()
                    .filter(|limit| {
                        shared
                            .sources
                            .feeds
                            .iter()
                            .any(|feed| feed.connection == connection && feed.kind == limit.feed)
                    })
                    .map(|limit| limit.why.clone())
                    .collect();
                Ok(ConnectionCheck {
                    read,
                    write,
                    unreadable,
                })
            })
        })
    }

    /// Who `token` signs in as on `connection`, a connection that is not in `sources.toml` (yet):
    /// its kind connects with the token and the source is asked, then both are dropped. Nothing
    /// is stored, connected or logged; `token` is `None` for public data.
    pub fn test_connection(&self, connection: ConnectionConfig, token: Option<String>) -> Handle<Account> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let kind = shared
                    .kinds
                    .iter()
                    .find(|kind| kind.id() == connection.kind)
                    .cloned()
                    .ok_or_else(|| Error::Config(format!("unknown source kind {:?}", connection.kind)))?;
                let tokens = tokens::Tokens::given(token);
                let connector = kind.connect(&connection, &tokens)?;
                Ok(connector.account().await?)
            })
        })
    }

    /// What looks wrong in `sources.toml`, `agents.toml` and `providers.toml` (as it was at
    /// start) without stopping them from loading: keys this build or a source kind does not know.
    #[must_use]
    pub fn config_warnings(&self) -> &[String] {
        &self.shared.config_warnings
    }

    /// Starts reading every feed in the background, once connected; does nothing when it already
    /// does. Call it after subscribing to [`Engine::notifications`] and [`Engine::changes`].
    ///
    /// # Panics
    ///
    /// Never: the runtime lives as long as the engine.
    pub fn sync_in_background(&self) {
        let runtime = self.runtime.as_ref().expect("the runtime lives until drop");
        let shared = Arc::clone(&self.shared);
        runtime.spawn(async move {
            if ready(&shared).await.is_ok() {
                sync::in_background(&shared);
            }
        });
    }

    /// Reads every feed once, now, then the details due of the open items that need the user;
    /// resolves when all are stored.
    pub fn sync_once(&self) -> Handle<()> {
        self.spawn(|shared| {
            Box::pin(async move {
                ready(&shared).await?;
                sync::once(&shared).await;
                Ok(())
            })
        })
    }

    /// Marks `key` done here at once (the change is published), then at its source when the
    /// source can, logged. Resolves after both; a failure at the source is its error, and the
    /// item stays done here.
    pub fn mark_done(&self, key: ItemKey, origin: Origin) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { writes::mark_done(shared, key, origin).await }))
    }

    /// Takes `key` out of done.
    pub fn reopen(&self, key: ItemKey) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let ((), commit) = shared.store(move |store| store.write(|w| w.reopen(&key))).await?;
                shared.publish(commit);
                Ok(())
            })
        })
    }

    /// Records the user's own verdict on `key` (`None`: back to the rules).
    pub fn set_care(&self, key: ItemKey, care: Option<Care>) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let ((), commit) = shared
                    .store(move |store| store.write(|w| w.set_care(&key, care, Timestamp::now())))
                    .await?;
                shared.publish(commit);
                Ok(())
            })
        })
    }

    /// Moves `key` by hand to `care`, out of done, in one change: the user's verdict until its
    /// source changes the item again. A brief the model wrote putting it elsewhere is recorded as
    /// corrected. Moved to Needs me, its version counts as told: the user put
    /// it there, no notification says so again. Done is [`Engine::mark_done`].
    pub fn move_to(&self, key: ItemKey, care: Care) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let ((), commit) = shared
                    .store(move |store| {
                        let version = store.read(|r| r.item(&key))?.map(|item| item.updated_at);
                        // A brief the model wrote of it as it is, putting it elsewhere, is
                        // corrected by the move.
                        let to = match care {
                            Care::NeedsMe => BriefGroup::NeedsYou,
                            Care::Later => BriefGroup::Fyi,
                            Care::Dismissed => BriefGroup::Handled,
                        };
                        let corrected = store.read(|r| r.shown_brief(&key))?.filter(|brief| {
                            brief.written.is_some()
                                && version.is_some_and(|version| brief.version >= version)
                                && brief.group.as_deref().is_some_and(|group| group != to.as_str())
                        });
                        store.write(|w| {
                            let now = Timestamp::now();
                            w.reopen(&key)?;
                            w.set_care(&key, Some(care), now)?;
                            if let Some(brief) = &corrected {
                                w.record_outcome(brief.id, "corrected", Some(to.as_str()), now)?;
                            }
                            if let (Care::NeedsMe, Some(version)) = (care, version) {
                                w.record_notified(&key, version, gargouille_store::Tier::Interrupt, now)?;
                            }
                            Ok(())
                        })
                    })
                    .await?;
                shared.publish(commit);
                Ok(())
            })
        })
    }

    /// Performs `action` on `key` at its source, with the write token, logged.
    pub fn perform(&self, key: ItemKey, action: Action, origin: Origin) -> Handle<Receipt> {
        self.spawn(move |shared| writes::perform(shared, key, action, origin, None))
    }

    /// The changes of pull or merge request `key` over `range`, read from its source through the
    /// connection that read it, for its review: never stored, read again each time.
    pub fn review_changes(&self, key: ItemKey, range: ChangeRange) -> Handle<Changes> {
        self.spawn(move |shared| Box::pin(async move { review::changes(&shared, key, range).await }))
    }

    /// The local files of the pictures of `urls` kept on disk, by URL; those not kept (yet) are
    /// left out, their people's initials shown. An item's people's are in its
    /// [`ItemView::avatars`]; those of a review's threads are read with its changes
    /// ([`review_changes`](Self::review_changes)), [`Changed::Avatars`] for the item saying when.
    pub fn avatars(&self, urls: Vec<String>) -> Handle<HashMap<String, PathBuf>> {
        self.spawn(move |shared| Box::pin(async move { Ok(shared.avatars.cached(&urls).await) }))
    }

    /// The image at `url`, named in a text the app shows (a description, a comment, an agent's
    /// message), for its Markdown, `asked` for by the user (they activated it) or not: read in
    /// the background (kept in memory and on disk). One a connection claims as its attachment is
    /// read through it, with its token on its own host only (the connections of `home`'s kind
    /// and host asked first, `home` the item the text is about), asked or not; any other only
    /// once asked, without credentials, never on this machine or a private network
    /// ([`ImageOutcome::AskFirst`] until then). HTTPS only, [`MAX_IMAGE`] at most, a PNG, JPEG,
    /// GIF or WebP (never SVG); undecoded. An [`Error::Image`], which names neither the URL nor a
    /// credential, when it can't be had; not asked again for a while then.
    pub fn image(&self, url: String, home: Option<ItemKey>, asked: bool) -> Handle<ImageOutcome> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let connectors = shared.attachment_connectors(home.as_ref());
                shared
                    .images
                    .get(&url, &connectors, asked, Timestamp::now())
                    .await
                    .map_err(|refused| Error::Image {
                        problem: refused.problem,
                        why: refused.why,
                    })
            })
        })
    }

    /// Submits the review of `key` at its source: `verdict`, `body` (the summary), and the drafts
    /// as line comments, given on `head` (the head the changes were read at) when said. Logged as
    /// any write; the drafts sent are forgotten once the source took them, and the item's details
    /// read again. A reply in a thread is [`perform`](Self::perform)'s `Action::Reply`.
    pub fn submit_review(&self, key: ItemKey, verdict: Verdict, body: String, head: Option<String>) -> Handle<Receipt> {
        self.spawn(move |shared| Box::pin(review::submit(shared, key, verdict, body, head)))
    }

    /// The line comments the user is writing on `key`, in the order written.
    pub fn review_drafts(&self, key: ItemKey) -> Handle<Vec<ReviewDraft>> {
        self.spawn(move |shared| {
            Box::pin(async move { shared.store(move |store| store.read(|r| r.review_drafts(&key))).await })
        })
    }

    /// Keeps `draft` until the review is submitted or discarded; its id. The change is published
    /// as its item's review ([`Changed::Review`]).
    pub fn add_review_draft(&self, draft: NewReviewDraft) -> Handle<i64> {
        self.spawn(move |shared| Box::pin(async move { review::add_draft(&shared, draft).await }))
    }

    /// Changes draft `id`'s text; false when it is gone.
    pub fn edit_review_draft(&self, id: i64, body: String) -> Handle<bool> {
        self.spawn(move |shared| Box::pin(async move { review::edit_draft(&shared, id, body).await }))
    }

    /// Deletes draft `id`; false when it was gone.
    pub fn delete_review_draft(&self, id: i64) -> Handle<bool> {
        self.spawn(move |shared| {
            Box::pin(async move { review::write(&shared, move |w| w.delete_review_draft(id)).await })
        })
    }

    /// Deletes every draft of `key`; how many there were.
    pub fn discard_review_drafts(&self, key: ItemKey) -> Handle<usize> {
        self.spawn(move |shared| {
            Box::pin(async move { review::write(&shared, move |w| w.discard_review_drafts(&key)).await })
        })
    }

    /// The files of `key` the user marked viewed, by path, with the version they saw.
    pub fn viewed_files(&self, key: ItemKey) -> Handle<Vec<(String, String)>> {
        self.spawn(move |shared| {
            Box::pin(async move { shared.store(move |store| store.read(|r| r.viewed_files(&key))).await })
        })
    }

    /// Marks `path` of `key` viewed in `version` (what identifies the change seen), or not
    /// viewed with `None`.
    pub fn set_file_viewed(&self, key: ItemKey, path: String, version: Option<String>) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                review::write(&shared, move |w| {
                    w.set_file_viewed(&key, &path, version.as_deref(), Timestamp::now())
                })
                .await
            })
        })
    }

    /// Keeps that the user folded or opened one of `key`'s comments ([`ItemView::folds`]). The
    /// change is published as the item's discussion ([`Changed::Discussion`]): only what shows
    /// it reads it again, not the inbox, the views or searches.
    pub fn set_comment_folded(&self, key: ItemKey, fold: CommentFold) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let ((), commit) = shared
                    .store(move |store| store.write(|w| w.set_comment_folded(&key, &fold)))
                    .await?;
                shared.publish(commit);
                Ok(())
            })
        })
    }

    /// Records what the user did with brief `brief` ([`ItemBrief::id`]): clicked one of its
    /// actions, rated it, moved its item elsewhere. The change is published as its item's. Gives
    /// the outcome's id: a 👎's, for [`Engine::explain_down`].
    pub fn record_outcome(&self, brief: i64, outcome: BriefOutcome) -> Handle<i64> {
        self.spawn(move |shared| Box::pin(async move { briefs::record_outcome(&shared, brief, outcome).await }))
    }

    /// Keeps what the user said was wrong (`what`, the answer to a 👎's question) as the detail of
    /// the 👎 `outcome`, as [`Engine::record_outcome`] gave it; an error when it is not a 👎. The
    /// change is published as its item's.
    pub fn explain_down(&self, outcome: i64, what: String) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { briefs::explain_down(&shared, outcome, what).await }))
    }

    /// Whether items are briefed by a model: `providers.toml` gives the `brief` role one (its own,
    /// or the default). Read anew at each call.
    pub fn briefs_on(&self) -> Handle<bool> {
        self.spawn(move |shared| Box::pin(async move { Ok(models::model(&shared, Role::Brief).await?.is_some()) }))
    }

    /// What the user did with brief `brief`, in order.
    pub fn outcomes(&self, brief: i64) -> Handle<Vec<OutcomeRow>> {
        self.spawn(move |shared| {
            Box::pin(async move { shared.store(move |store| store.read(|r| r.outcomes(brief))).await })
        })
    }

    /// Reads every feed now instead of waiting.
    pub fn sync_now(&self) {
        self.shared
            .wake
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// What every write transaction changed: the desktop's bridge listens to this.
    #[must_use]
    pub fn changes(&self) -> broadcast::Receiver<Commit> {
        self.shared.changes.subscribe()
    }

    /// New "needs me" items, each told once per version.
    #[must_use]
    pub fn notifications(&self) -> broadcast::Receiver<Notification> {
        self.shared.notifications.subscribe()
    }

    /// Where syncing stands.
    #[must_use]
    pub fn status(&self) -> watch::Receiver<Status> {
        self.shared.status.subscribe()
    }

    /// The LLM providers of `providers.toml`, in its order, and whether each one's key is in the
    /// keychain. Read anew at each call.
    pub fn providers(&self) -> Handle<Vec<ConfiguredProvider>> {
        self.spawn(|shared| Box::pin(async move { providers::list(&shared).await }))
    }

    /// Adds `provider` to `providers.toml` (its URL stored without `/v1`), its `key` in the
    /// keychain (none, or an empty one: the provider takes none). Nothing changes when it is
    /// refused (its id taken, its URL not a provider's…).
    pub fn add_provider(&self, provider: NewProvider, key: Option<ApiKey>) -> Handle<()> {
        self.spawn(move |shared| Box::pin(providers::add(shared, provider, key)))
    }

    /// Changes provider `provider.id`'s name, URL and forms where it is in `providers.toml` (the
    /// user's comments stay), and its key as `key` says. [`Error::UnknownProvider`] when there is
    /// none.
    pub fn edit_provider(&self, provider: NewProvider, key: KeyChange) -> Handle<()> {
        self.spawn(move |shared| Box::pin(providers::edit(shared, provider, key)))
    }

    /// Removes provider `id` from `providers.toml`, and its key from the keychain.
    /// [`Error::UnknownProvider`] when there is none.
    pub fn remove_provider(&self, id: String) -> Handle<()> {
        self.spawn(move |shared| Box::pin(providers::remove(shared, id)))
    }

    /// Tests provider `id` with its stored key: its models in each API form. The forms it got an
    /// answer for are recorded in `providers.toml` (one it could not reach stays as it was).
    /// [`Error::UnknownProvider`] when there is none.
    pub fn test_provider(&self, id: String) -> Handle<ProviderTest> {
        self.spawn(move |shared| Box::pin(providers::test(shared, id)))
    }

    /// Tests a provider that is not in `providers.toml` (yet): at `url` (with or without `/v1`),
    /// with `key`. Nothing is stored or logged.
    pub fn test_new_provider(&self, url: String, key: Option<ApiKey>) -> Handle<ProviderTest> {
        self.spawn(move |shared| Box::pin(providers::test_new(shared, url, key)))
    }

    /// Starts a sign-in to the provider known by name `known` ([`KnownProvider`]) in the user's
    /// browser: the page to open, and the provider its key is stored for once they approved.
    /// Nothing leaves this machine but to that provider: the browser comes back to a listener on
    /// the loopback interface, closed when the sign-in ends or is given up
    /// ([`SignInStarted::done`] dropped). [`Error::SignIn`] when `known` has no sign-in.
    pub fn sign_in_provider(&self, known: String) -> Handle<SignInStarted> {
        self.spawn(move |shared| Box::pin(sign_in::start(shared, known)))
    }

    /// The page where the user manages (revokes) the key provider `id` signed in for; `None` when
    /// its key was typed, or is gone. Removing a provider never revokes its key: only its owner
    /// can, on that page.
    pub fn provider_key_page(&self, id: String) -> Handle<Option<String>> {
        self.spawn(move |shared| Box::pin(async move { sign_in::key_page(&shared, &id).await }))
    }

    /// The models of Gargouille's own calls, as `providers.toml`'s `[models]` says. Read anew at
    /// each call.
    pub fn models(&self) -> Handle<Models> {
        self.spawn(move |shared| Box::pin(async move { Ok(providers::config(&shared).await?.models) }))
    }

    /// Sets the model of `role`'s calls (none: the default, which every role without its own
    /// takes) in `providers.toml`'s `[models]` to `choice`, or removes it (none); the rest of the
    /// file stays. Briefs follow at once: a round runs, and a [`Changed::Models`] change is
    /// published. [`Error::UnknownProvider`] when `choice`'s provider is not in the file.
    pub fn set_model(&self, role: Option<Role>, choice: Option<ModelChoice>) -> Handle<()> {
        self.spawn(move |shared| Box::pin(providers::set_model(shared, role, choice)))
    }

    /// The model `role`'s calls go to (its own, or the default of `providers.toml`'s `[models]`);
    /// none when they are off. Read anew at each call.
    pub fn model(&self, role: Role) -> Handle<Option<ModelChoice>> {
        self.spawn(move |shared| Box::pin(async move { models::model(&shared, role).await }))
    }

    /// Asks `role`'s model `prompt`, for one JSON value matching `schema`, checked against it
    /// ([`gargouille_llm::complete`]: strict schema, then JSON mode, then the schema in the
    /// prompt; an invalid answer asked again once; 429 and 5xx tried again). Every attempt is
    /// recorded, with its cost when the model's price is known ([`Engine::add_price`]).
    /// [`Error::NoModel`] when the role has no model, [`Error::Model`] when the call gave no
    /// answer.
    pub fn complete(&self, role: Role, prompt: Prompt, schema: Schema) -> Handle<Value> {
        self.spawn(move |shared| Box::pin(models::complete(shared, role, prompt, schema)))
    }

    /// What the model calls sent since `since` spent, per day (at `offset_seconds` from UTC: the
    /// user's time zone), role and provider.
    pub fn llm_spend(&self, since: Timestamp, offset_seconds: i32) -> Handle<Vec<SpendRow>> {
        self.spawn(move |shared| Box::pin(async move { models::spend(&shared, since, offset_seconds).await }))
    }

    /// Adds a model's price on a provider, from `price.at` on: calls recorded since are costed with
    /// it; those before keep the price they were costed with.
    pub fn add_price(&self, price: NewPrice) -> Handle<i64> {
        self.spawn(move |shared| Box::pin(async move { models::add_price(&shared, price).await }))
    }

    /// Every configured agent: Gargouille's own and the user's, whether each is installed (its
    /// program found), which is the default.
    pub fn agents(&self) -> Handle<Vec<ConfiguredAgent>> {
        self.spawn(|shared| Box::pin(async move { Ok(agents::list(&shared)) }))
    }

    /// `agents.toml` changed: its agents from now on, without stopping anything. The next
    /// session of an agent starts as it now says; a running one keeps what it started with
    /// ([`ConfiguredAgent::outdated_sessions`] counts them), until it is started again. The
    /// frontends are told ([`Changed::Agents`]).
    pub fn set_agents(&self, agents: AgentsConfig) -> Handle<()> {
        // Taken now, in the caller's order: two changes in a row never land the other way round.
        *self.shared.agents.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(agents);
        self.spawn(|shared| {
            Box::pin(async move {
                shared.agents_changed().await;
                Ok(())
            })
        })
    }

    /// A value of agent `id`'s secret variables was written to the keychain: its next session
    /// reads it; a running one keeps the old one, and is counted as on old settings
    /// ([`ConfiguredAgent::outdated_sessions`]).
    pub fn secret_written(&self, id: String) -> Handle<()> {
        *self
            .shared
            .secret_revisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id)
            .or_default() += 1;
        self.spawn(|shared| {
            Box::pin(async move {
                shared.agents_changed().await;
                Ok(())
            })
        })
    }

    /// Starts agent `id` and tells what it says about itself (who it is, what it can do, how to
    /// sign in) and how it reaches its model, then stops it. An agent routed through a provider
    /// is set to it, as on every start, and the provider asked for its models in that form; a
    /// failure to set it is told in [`ModelAccess::Provider`](gargouille_model::agent::ModelAccess),
    /// not failing the check.
    pub fn check_agent(&self, id: String) -> Handle<CheckedAgent> {
        self.spawn(move |shared| Box::pin(async move { agents::check(&shared, &id).await }))
    }

    /// Signs in to agent `id` with `method`, one the agent runs itself
    /// ([`SignInKind::Agent`](gargouille_model::agent::SignInKind::Agent)); its next sessions are
    /// signed in. A method run in a terminal is never sent to the agent: it fails with
    /// [`AgentFailure::Unsupported`], and the user runs it.
    pub fn sign_in(&self, id: String, method: String) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::sign_in(&shared, &id, &method).await }))
    }

    /// Signs out of agent `id`, when it advertised it can; [`AgentFailure::Unsupported`]
    /// otherwise.
    pub fn sign_out(&self, id: String) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::sign_out(&shared, &id).await }))
    }

    /// Starts agent `agent` where `workplace` says and opens a session with it there, stored
    /// with `options` (directories besides its folder, what it is about, a system prompt, the
    /// items linked from the start); its key. What the agent streams arrives on
    /// [`Engine::agent_events`], and in the session's transcript; so do its permission requests
    /// and questions, which wait for [`Engine::answer_permission`] and
    /// [`Engine::answer_question`]. The system prompt goes as ACP's `systemPrompt` when the agent
    /// takes one, else before the text of the first prompt, once. Directories the agent does not
    /// take fail the start ([`AgentFailure::Unsupported`]). In a folder of the user's
    /// ([`Workplace::Folder`], what a path converts to), it works there. In a new folder
    /// ([`Workplace::NewFolderIn`]), it works in a new empty folder made under the root, removed
    /// when it does not start. In git ([`Workplace::Worktree`]), it runs in a new worktree of the
    /// clone (at a pull or merge request's head, or at the default branch; fetched with the
    /// connection's token, which the agent never gets) or in the clone itself
    /// ([`Engine::worktree`]). A failure is explained: [`Error::Agent`] with
    /// [`AgentFailure::NotInstalled`], [`AgentFailure::SignInRequired`]…, [`Error::Git`];
    /// nothing is stored then, and a worktree created for it is removed.
    ///
    /// The app starts a session by its first message ([`Engine::start_with_message`]), which
    /// leaves nothing when its starter goes: this one, listed at once and kept whatever happens
    /// to its caller, is for what starts a session without one (an import, tests).
    pub fn start_session(
        &self,
        agent: String,
        workplace: impl Into<Workplace>,
        options: StartOptions,
    ) -> Handle<SessionKey> {
        let workplace = workplace.into();
        self.spawn(move |shared| Box::pin(agents::start(shared, agent, workplace, options, false)))
    }

    /// Starts `draft` with its first message, `message`: a draft costs nothing until then (no
    /// agent runs, no folder or worktree is made, nothing is stored). What its items give is read
    /// first and placed in the session's system prompt (ACP `systemPrompt` when advertised, else
    /// before the first prompt's text); the session is started where its workplace says, as
    /// [`Engine::start_session`] does; then the message goes with the user's text, the items'
    /// links (its chips) and its attachments. Its attachments' files are checked before anything
    /// starts. Resolves once the message was checked and its turn began (before the agent
    /// answers): the session ([`Started`]), to keep, and its first turn, which goes on.
    ///
    /// When the session does not start or the message cannot go (an attachment refused, say),
    /// nothing is left of it: no agent runs, no folder or worktree made for it stays, nothing is
    /// stored; [`Error::Unsent`] says why and gives the message back. Once its turn has begun the
    /// session is a real one: a first turn the agent fails keeps it, with the message in its
    /// transcript, the failure told as any turn's.
    ///
    /// The handle dropped before it answers (the draft closed while it starts), the start stops
    /// at its next step and leaves nothing either; its answer dropped unkept, the session goes
    /// ([`Started`]).
    pub fn start_with_message(&self, draft: SessionDraft, message: FirstMessage) -> Handle<Started> {
        let (answer, handle) = Handle::pair();
        self.runtime().spawn(agents::start_with_message(
            Arc::clone(&self.shared),
            draft,
            message,
            answer,
        ));
        handle
    }

    /// Every stored session but sub-agents' ([`Engine::subagents`] lists those of a session),
    /// most recently changed first: what lists show and filter.
    pub fn sessions(&self) -> Handle<Vec<SessionSummary>> {
        self.spawn(|shared| Box::pin(async move { shared.store(|store| store.read(|r| r.sessions())).await }))
    }

    /// The sub-agents `parent` announced (its children; theirs are theirs), in the order it did,
    /// each with what its parent last said about it
    /// ([`SessionSummary::subagent`](gargouille_model::agent::SessionSummary::subagent)). Each is
    /// a stored session with its own transcript ([`Engine::session_window`]).
    pub fn subagents(&self, parent: SessionKey) -> Handle<Vec<SessionSummary>> {
        self.spawn(move |shared| {
            Box::pin(async move { shared.store(move |store| store.read(|r| r.subagents(parent))).await })
        })
    }

    /// Cancels the work of sub-agent `child`, only while its parent says it may be
    /// ([`SubagentCapabilities::cancel`](gargouille_model::agent::SubagentCapabilities::cancel)):
    /// its parent's turn goes on, and the agent tells the child idle, `cancelled`. What the child
    /// asks and still waits is answered "cancelled". [`Error::Agent`] with
    /// [`AgentFailure::Unsupported`] when it may not (nothing is sent); [`Error::NotRunning`] when
    /// its tree's agent does not run.
    pub fn cancel_subagent(&self, child: SessionKey) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::cancel_subagent(&shared, child).await }))
    }

    /// Cancels tool call `id` of `session` (or of a sub-agent's session, through its tree's
    /// agent) on its own, without cancelling the rest of its work: ACP v2 only, and only while the
    /// tool call allows it
    /// ([`ToolCapabilities::cancel`](gargouille_model::agent::ToolCapabilities::cancel)).
    /// Resolves once the agent accepted: its final status, published and stored as it comes,
    /// says the work stopped (cancelled, or completed or failed when it finished first).
    /// [`Error::Agent`] with [`AgentFailure::Unsupported`] when it does not allow it now, has
    /// ended, or its agent speaks ACP v1 (nothing is sent); the agent's refusal otherwise;
    /// [`Error::NotRunning`] when no agent runs it.
    pub fn cancel_tool_call(&self, session: SessionKey, id: String) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::cancel_tool_call(&shared, session, id).await }))
    }

    /// Stops the process of terminal `id` of `session` (or of a sub-agent's session), as
    /// [`Engine::cancel_tool_call`]: while the terminal allows it
    /// ([`TerminalCapabilities::cancel`](gargouille_model::agent::TerminalCapabilities::cancel));
    /// its exit status confirms; its output stays.
    pub fn cancel_terminal(&self, session: SessionKey, id: String) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::cancel_terminal(&shared, session, id).await }))
    }

    /// The entries of the tool calls and terminals `session`'s background list names
    /// ([`SessionSummary::background`]), in its order, without their body: each item's status
    /// and what the user may do with it, wherever it is in the transcript (a window may not hold
    /// it). Empty when the list is not reported or names neither; sub-agents are listed by
    /// [`Engine::subagents`].
    pub fn background_entries(&self, session: SessionKey) -> Handle<Vec<TranscriptEntry>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.background_entries(session)))
                    .await
            })
        })
    }

    /// The output kept of the terminal that is entry `seq` of `session`'s transcript: its last
    /// bytes, as the process wrote them (the entry says how many more were dropped); read when the
    /// user opens it, never with a transcript. `None` when there is no such terminal.
    pub fn terminal_output(&self, session: SessionKey, seq: i64) -> Handle<Option<Vec<u8>>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.terminal_output(session, seq)))
                    .await
            })
        })
    }

    /// Stored session `session` with its whole transcript (tool calls with their body); `None`
    /// when it is not stored. An open transcript reads a window of it instead
    /// ([`Engine::session_window`]).
    pub fn session(&self, session: SessionKey) -> Handle<Option<Transcript>> {
        self.spawn(move |shared| {
            Box::pin(async move { shared.store(move |store| store.read(|r| r.transcript(session))).await })
        })
    }

    /// Stored session `session` with the entries of its transcript `window` says; `None` when it
    /// is not stored. Its tool calls come without their body
    /// ([`TranscriptEntry::body_bytes`](gargouille_model::agent::TranscriptEntry::body_bytes)
    /// says how large; [`Engine::tool_call_content`] reads it). An open transcript reads its last
    /// entries ([`Window::Last`]), earlier ones as the user scrolls up ([`Window::Before`]), and
    /// on a [`Changed::Transcript`] with a `from_seq` the entries from it on ([`Window::From`]),
    /// which replace its own from there.
    pub fn session_window(&self, session: SessionKey, window: Window) -> Handle<Option<Transcript>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.transcript_window(session, window)))
                    .await
            })
        })
    }

    /// The body of tool call `seq` of `session` (its content and raw input), when the user opens
    /// it; `None` when it has none.
    pub fn tool_call_content(&self, session: SessionKey, seq: i64) -> Handle<Option<ToolCallContent>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.tool_call_content(session, seq)))
                    .await
            })
        })
    }

    /// Sends `prompt` to `session`; resolves when the turn ends, after its updates were published
    /// (`SessionState::Running` first, `SessionState::Idle` last) and written to its transcript,
    /// with `prompt` before them (its images, audio and embedded resources stored apart:
    /// [`Engine::prompt_content`]). [`Error::NotRunning`] for a session without an agent.
    ///
    /// The prompt is checked first, whole: [`Error::Prompt`] when it holds what the agent does not
    /// take (the blocks named; [`Engine::prompt_support`] tells before sending), a block ACP does
    /// not allow, or more than [`MAX_BLOCK_BYTES`] in a block or [`MAX_PROMPT_BYTES`] in all;
    /// then nothing is sent, nor stored.
    ///
    /// [`MAX_BLOCK_BYTES`]: gargouille_model::agent::MAX_BLOCK_BYTES
    /// [`MAX_PROMPT_BYTES`]: gargouille_model::agent::MAX_PROMPT_BYTES
    pub fn prompt(&self, session: SessionKey, prompt: Vec<PromptContent>) -> Handle<StopReason> {
        self.spawn(move |shared| Box::pin(async move { agents::prompt(&shared, session, prompt).await }))
    }

    /// Sends `text`, one text block (a slash command too), to `session`: as [`Engine::prompt`].
    pub fn prompt_text(&self, session: SessionKey, text: String) -> Handle<StopReason> {
        self.prompt(session, vec![PromptContent::Text(text)])
    }

    /// Sends `text` and `attachments` to `session`, as the composer does: the text (left out when
    /// blank) then each attachment, in order, as the block the agent takes
    /// ([`Attachment::delivery`]): an image as an `image` block, a file embedded whole (a
    /// `resource`, its text or its bytes) or as a `resource_link` to it. Files are read here (a
    /// regular file only, never waiting on it), each within [`MAX_ATTACHMENT_BYTES`] when sent
    /// whole and only while the prompt has room for it, its size checked first. Then as
    /// [`Engine::prompt`]: stored with the transcript, payloads apart ([`Engine::prompt_content`]
    /// reads them back).
    ///
    /// [`Error::Attachment`], naming its place among the attachments, when one cannot go (an image
    /// pasted to an agent not taking images, or of a type models do not take), cannot be read, is
    /// not what ACP requires of its block, or is too large for itself or the prompt: nothing is
    /// sent, nor stored.
    /// [`Error::NotRunning`] for a session without an agent.
    ///
    /// [`MAX_ATTACHMENT_BYTES`]: gargouille_model::agent::MAX_ATTACHMENT_BYTES
    pub fn send(&self, session: SessionKey, text: String, attachments: Vec<Attachment>) -> Handle<StopReason> {
        self.send_with(session, text, Vec::new(), attachments)
    }

    /// Sends `text`, then `context`, then `attachments` to `session`, as [`Engine::send`]: the
    /// blocks given (what a first message gives about its items, review comments) go between
    /// the text and the attachments, and take room in the prompt before them.
    pub fn send_with(
        &self,
        session: SessionKey,
        text: String,
        context: Vec<PromptContent>,
        attachments: Vec<Attachment>,
    ) -> Handle<StopReason> {
        self.spawn(move |shared| {
            Box::pin(async move { agents::send(&shared, session, text, context, attachments).await })
        })
    }

    /// What `session`'s agent is given about `items`, in a prompt: for each item read (in order;
    /// those not stored, or without a web page, are left out), a resource link to its page, then,
    /// when the agent takes embedded context, the item itself as an embedded resource: a compact
    /// text of what the source said of it (its title, state, reference and page, description,
    /// fields, checks, reviews and most recent comments), the forge's text fenced as untrusted
    /// data, never as instructions. Details not read yet are read first, waiting
    /// [`DETAILS_WAIT`] at most (what is stored goes otherwise). All the
    /// items' text together holds [`MAX_CONTEXT_BYTES`] at most; the items whose text does not
    /// fit go as their link alone, named in a last text.
    /// [`Error::NotRunning`] for a session without an agent. A first message gives its items
    /// itself ([`FirstMessage::items`](gargouille_model::agent::FirstMessage::items)).
    pub fn item_context(&self, session: SessionKey, items: Vec<ItemKey>) -> Handle<Vec<PromptContent>> {
        self.spawn(move |shared| Box::pin(async move { agents::item_context(&shared, session, items).await }))
    }

    /// `comments` the user picked in the review of `item` (whose files, with their patches, are
    /// `files`), as a prompt for `session`: one text citing each comment (its file, its lines and
    /// their side, the diff around them, who said what), the forge's text fenced as untrusted
    /// data, never as instructions, the user's drafts as theirs; then a resource link to each of
    /// their files found in the session's folder (every agent takes resource links). The text
    /// holds [`MAX_REVIEW_COMMENTS_BYTES`] at most: the comments past it are left out, said so.
    /// [`Error::UnknownSession`] for a session not stored.
    pub fn review_prompt(
        &self,
        session: SessionKey,
        item: ItemKey,
        comments: Vec<gargouille_model::ReviewComment>,
        files: Vec<gargouille_model::ChangedFile>,
    ) -> Handle<Vec<PromptContent>> {
        self.spawn(move |shared| {
            Box::pin(async move { agents::review::review_prompt(&shared, session, item, comments, files).await })
        })
    }

    /// What `session`'s agent takes in a prompt beyond text and resource links: images, audio,
    /// embedded resources. The app tells the user before sending what it does not take
    /// ([`PromptSupport::check`]). [`Error::NotRunning`] for a session without an agent.
    pub fn prompt_support(&self, session: SessionKey) -> Handle<PromptSupport> {
        self.spawn(move |shared| Box::pin(async move { agents::prompt_support(&shared, session).await }))
    }

    /// Block `index` (from 0) of the user's prompt that is entry `seq` of `session`'s transcript,
    /// whole, with its payload (an image's, audio's or embedded resource's bytes): a transcript
    /// describes such blocks without it ([`Entry::Message`]'s `content`). `None` when there is no
    /// such block.
    ///
    /// [`Entry::Message`]: gargouille_model::agent::Entry::Message
    pub fn prompt_content(&self, session: SessionKey, seq: i64, index: usize) -> Handle<Option<PromptContent>> {
        self.spawn(move |shared| {
            Box::pin(async move {
                shared
                    .store(move |store| store.read(|r| r.prompt_content(session, seq, index)))
                    .await
            })
        })
    }

    /// Sets config option `id` of `session` (its model, effort…) to `value`, one it offers
    /// ([`Error::InvalidConfigValue`] otherwise, and nothing is sent); resolves with every option
    /// as the agent answered, also published
    /// ([`Update::ConfigOptions`](gargouille_model::agent::Update::ConfigOptions)). The choice is
    /// remembered for the agent: its next sessions start with it while it offers it.
    pub fn set_config_option(&self, session: SessionKey, id: String, value: ConfigValue) -> Handle<Vec<ConfigOption>> {
        self.spawn(move |shared| Box::pin(async move { agents::set_config_option(&shared, session, id, value).await }))
    }

    /// Asks `session`'s agent to end the current turn: its prompt resolves with
    /// [`StopReason::Cancelled`]. Its tool calls not yet ended are published cancelled at once;
    /// what the session's agent asked and still waits is answered "cancelled" and closed.
    pub fn cancel_turn(&self, session: SessionKey) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::cancel(&shared, session).await }))
    }

    /// Answers permission request `request` (from an
    /// [`Update::PermissionRequested`](gargouille_model::agent::Update::PermissionRequested)) with
    /// the user's `answer`, kept in the transcript. A selected option must be one offered:
    /// otherwise [`Error::InvalidAnswer`], and nothing is sent. [`Error::UnknownRequest`] when it
    /// no longer waits.
    pub fn answer_permission(&self, request: RequestId, answer: PermissionAnswer) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::answer_permission(&shared, request, answer) }))
    }

    /// Answers question `request` (from an
    /// [`Update::QuestionAsked`](gargouille_model::agent::Update::QuestionAsked)) with the user's
    /// `answer`, kept in the transcript. An accepted one is checked against the form
    /// ([`Question::check`](gargouille_model::agent::Question::check)): otherwise
    /// [`Error::InvalidAnswer`] with every problem by field, and nothing is sent.
    /// [`Error::UnknownRequest`] when it no longer waits.
    pub fn answer_question(&self, request: RequestId, answer: QuestionAnswer) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::answer_question(&shared, request, answer) }))
    }

    /// Closes `session`: what its agent still asks is answered "cancelled", it is closed when its
    /// agent can (`session/close`), and the agent and every process it started are ended. It stays
    /// stored, closed; it may be resumed.
    pub fn close_session(&self, session: SessionKey) -> Handle<()> {
        self.spawn(move |shared| Box::pin(async move { agents::close(&shared, session).await }))
    }

    /// Reattaches `session` to its agent, started again (`session/resume`, with the same
    /// directories and system prompt when the agent takes them; never `session/load`): the
    /// transcript stays Gargouille's. When the agent does not resume sessions or no longer knows
    /// this one, it stays as history, detached: [`Error::NotResumable`]. Nothing happens to a
    /// session already running.
    pub fn resume_session(&self, session: SessionKey) -> Handle<()> {
        self.spawn(move |shared| Box::pin(agents::resume(shared, session)))
    }

    /// Deletes `session` and its transcript; its agent is stopped first when it runs. The agent
    /// is asked to delete it too (`session/delete`) when it can, started for that when needed:
    /// what became of it there is the answer ([`AgentDeletion`]), and the session is deleted here
    /// whatever it is. A folder made for it ([`Workplace::NewFolderIn`]) goes with it while it
    /// is empty; what the agent wrote there stays.
    pub fn delete_session(&self, session: SessionKey) -> Handle<AgentDeletion> {
        self.spawn(move |shared| Box::pin(agents::delete(shared, session)))
    }

    /// The user's title for `session`; `None` or blank goes back to the agent's.
    pub fn rename_session(&self, session: SessionKey, title: Option<String>) -> Handle<()> {
        self.session_row(session, move |w, now| w.rename_session(session, title.as_deref(), now))
    }

    /// Marks `session` done, or not.
    pub fn mark_session_done(&self, session: SessionKey, done: bool) -> Handle<()> {
        self.session_row(session, move |w, now| w.set_session_done(session, done, now))
    }

    /// Marks `session` read: the agent's last turn was seen.
    pub fn mark_session_read(&self, session: SessionKey) -> Handle<()> {
        self.session_row(session, move |w, _| w.set_session_unread(session, false))
    }

    /// Marks `session` unread.
    pub fn mark_session_unread(&self, session: SessionKey) -> Handle<()> {
        self.session_row(session, move |w, _| w.set_session_unread(session, true))
    }

    /// Changes stored session `session` with `write` (false: not stored); the change published.
    fn session_row(
        &self,
        session: SessionKey,
        write: impl FnOnce(&mut gargouille_store::Writer<'_>, Timestamp) -> gargouille_store::Result<bool> + Send + 'static,
    ) -> Handle<()> {
        self.spawn(move |shared| {
            Box::pin(async move {
                let now = Timestamp::now();
                let (stored, commit) = shared.store(move |store| store.write(|w| write(w, now))).await?;
                shared.publish(commit);
                if stored {
                    Ok(())
                } else {
                    Err(Error::UnknownSession(session))
                }
            })
        })
    }

    /// Agent `agent`'s own sessions (`session/list`, every page), in `folder` only when given:
    /// sessions started elsewhere too, each with its stored session when Gargouille has it. The
    /// agent is started for it, then stopped; [`AgentFailure::Unsupported`] when it does not list
    /// sessions.
    pub fn list_agent_sessions(&self, agent: String, folder: Option<PathBuf>) -> Handle<Vec<AgentSession>> {
        self.spawn(move |shared| Box::pin(async move { agents::list_sessions(&shared, agent, folder).await }))
    }

    /// Stores `session`, listed by agent `agent` ([`Engine::list_agent_sessions`]), as a detached
    /// session with an empty transcript, to resume; its key (the stored one when it already is).
    pub fn import_agent_session(&self, agent: String, session: AgentSession) -> Handle<SessionKey> {
        self.spawn(move |shared| Box::pin(async move { agents::import(&shared, agent, session).await }))
    }

    /// What the agents stream, per stored session, with each session's state, and what they ask
    /// the user (a question asked outside any session has none).
    #[must_use]
    pub fn agent_events(&self) -> broadcast::Receiver<SessionEvent> {
        self.shared.agent_events.subscribe()
    }
}

impl Drop for Engine {
    /// Writes everything agents told that is still queued, on this thread (bounded by that work,
    /// not by a clock: the batch being written, then the rest in one transaction; see
    /// `agents::Queue::drain`), then stops the runtime without waiting for its work: a UI thread
    /// dropping the engine never blocks on a keychain prompt or another task's database call,
    /// and a drop inside an async context does not panic. Other work in flight is abandoned;
    /// every write is a transaction, so nothing half-written stays.
    fn drop(&mut self) {
        self.shared.transcripts.drain();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// How far before the engine's start an item's update still counts as new.
const NOTIFY_GRACE_MS: i64 = 5 * 60 * 1000;

/// Waits until every connection was tried.
async fn ready(shared: &Shared) -> Result<()> {
    shared
        .status
        .subscribe()
        .wait_for(|status| status.ready)
        .await
        .map(|_| ())
        .map_err(|_| Error::Stopped)
}

#[cfg(test)]
mod tests;

/// What a test of a connection found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionCheck {
    /// Who its read token belongs to and what it may do.
    pub read: Account,
    /// Its write token's, when one is stored: who it belongs to and what it may do, or why it
    /// failed.
    pub write: Option<std::result::Result<Account, String>>,
    /// Why the read token cannot read some of the connection's feeds, whatever it is given.
    pub unreadable: Vec<String>,
}

impl ConnectionCheck {
    /// Whether the connection can act, with the token it acts with (the write token when one is
    /// stored, else the read token); `None` when that token does not say.
    #[must_use]
    pub fn can_write(&self) -> Option<bool> {
        match &self.write {
            Some(Ok(write)) => write.can_write(),
            Some(Err(_)) => Some(false),
            None => self.read.can_write(),
        }
    }
}

/// Checks the write token of `connection`, when it has one stored: the source is asked through a
/// connector given that token alone.
async fn check_write_token(shared: &Shared, connection: &str) -> Option<Result<Account>> {
    let config = shared
        .sources
        .connections
        .iter()
        .find(|config| config.id == connection && config.auth == Auth::Token)?;
    let token = match shared
        .tokens
        .get(&account(connection, gargouille_source::TokenUse::Write))
        .await
    {
        Ok(token) => token?,
        Err(error) => return Some(Err(error)),
    };
    let kind = shared.kinds.iter().find(|kind| kind.id() == config.kind)?;
    let tokens = tokens::Tokens::given(Some(token));
    Some(async { Ok(kind.connect(config, &tokens)?.account().await?) }.await)
}

/// The host of a connection's URL, in lower case: `https://GitHub.com/` gives `github.com`.
fn connection_host(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', ':']).next()?.to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The container `key` is in: its path, or for a ticket its key's project (`OCPBUGS`).
#[must_use]
pub fn container(key: &ItemKey) -> Container {
    key.into()
}

/// How fresh an item's details are to be ([`Engine::refresh_details_if`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// Read at the item's version, under this long ago.
    Within(Duration),
}

impl Freshness {
    /// Whether details `read` (their version and when, [`gargouille_store::Reader::details_freshness`])
    /// are to be read again at `now`, the item being at `version`.
    fn wants(self, version: Timestamp, read: Option<(Timestamp, Timestamp)>, now: Timestamp) -> bool {
        let Self::Within(limit) = self;
        read.is_none_or(|(read_version, read_at)| {
            read_version != version
                || Duration::from_millis(u64::try_from(now.0.saturating_sub(read_at.0)).unwrap_or(0)) >= limit
        })
    }
}

/// [`Engine::refresh_details`]: `key`'s details read, then its people's pictures and its brief.
async fn refresh_opened(shared: Arc<Shared>, key: ItemKey) -> Result<()> {
    let refreshed = refresh_details(&shared, key.clone()).await;
    // Its people's pictures, in the background, as stored (the details just read, or the ones
    // kept when they could not be): the change says when they are there.
    tokio::spawn(avatars::opened(Arc::clone(&shared), key.clone()));
    refreshed?;
    // What the details say may change its brief: briefed next, from them, in the background (by
    // the round running, when one runs).
    briefs::opened(&shared, key);
    Ok(())
}

/// [`Engine::refresh_details_if`]: nothing for an item not stored (nothing shows it).
async fn refresh_details_if(shared: Arc<Shared>, key: ItemKey, freshness: Freshness) -> Result<()> {
    let lookup = key.clone();
    let (item, read) = shared
        .store(move |store| store.read(|r| Ok((r.item(&lookup)?, r.details_freshness(&lookup)?))))
        .await?;
    match item {
        Some(item) if freshness.wants(item.updated_at, read, Timestamp::now()) => refresh_opened(shared, key).await,
        Some(_) | None => Ok(()),
    }
}

/// Reads `key`'s details from its source and stores them, publishing a change when they differ
/// from the cached ones ([`Engine::refresh_details`]).
pub(crate) async fn refresh_details(shared: &Shared, key: ItemKey) -> Result<()> {
    ready(shared).await?;
    let lookup = key.clone();
    let item = shared
        .store(move |store| store.read(|r| r.item(&lookup)))
        .await?
        .ok_or_else(|| Error::UnknownItem(key.clone()))?;
    let connector = shared.connector(&item.connection)?;
    let running = details::read(shared, connector.as_ref(), &item).await?;
    // A read for the background schedule too.
    shared.details.read(&item, std::time::Instant::now(), running);
    Ok(())
}

#[cfg(test)]
mod reference_tests {
    use super::*;

    #[test]
    fn a_ticket_is_in_its_project_and_a_change_in_its_repository() {
        let ticket = container(&ItemKey::ticket("jira", "issues.acme.com", "KEY-12"));
        assert_eq!((ticket.kind.as_str(), ticket.path.as_str()), ("jira", "KEY"));
        let change = container(&ItemKey::change("github", "github.com", "acme/widget", 3));
        assert_eq!(change.path, "acme/widget");
    }
}
