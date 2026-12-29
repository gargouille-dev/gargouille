//! Coding agents over the [Agent Client Protocol](https://agentclientprotocol.com) (ACP).
//!
//! A [`Connection`] is one agent: a process spawned from an [`AgentCommand`] (or any byte stream,
//! in tests), initialised asking for ACP v2, the version Gargouille speaks; an agent that only
//! speaks v1 (deprecated here: frozen, kept until the agents users rely on speak v2) is spoken to
//! in v1 on the same connection. It opens sessions in a folder, sends them prompts,
//! cancels their turns, and hands every update the agent streams to a callback as an
//! [`Event`](gargouille_model::agent::Event).
//!
//! The updates are `gargouille_model::agent`'s, shaped like ACP v2 (messages with ids, tool calls
//! as upserts, plans with ids, a session state). The v1 adapter (`v1`) maps the wire onto them
//! and infers the session state from the prompts and their answers; the v2 adapter (`v2`) maps
//! v2's, whose agent tells the state. `wire` is the one a connection speaks, chosen from the
//! version negotiated through the SDK's protocol connector. Only this crate
//! depends on the ACP SDK, and none of its types leaves the adapters.
//!
//! - `process`: the agent in its own process group (Unix) or job object (Windows), so that
//!   stopping it ends every process it started;
//! - `connection`: the agent, its capabilities, sessions and turns;
//! - `requests`: what the agent asks the user, waiting for the answer, and the session states;
//! - `v2`: the ACP v2 adapter;
//! - `v1`: the ACP v1 adapter, deprecated (frozen: bug fixes only) for agents not speaking v2 yet;
//! - `wire`: the adapter a connection speaks, and the negotiation;
//! - `recording` (features `test-support`, `recorder`): a recorded session, JSONL;
//! - `replay` (feature `test-support`): the agent side of a recording, played to a client
//!   (`fake-agent --replay`);
//! - `recorder` (feature `recorder`): records a session with a real agent
//!   (`cargo xtask record-agent`). The app enables neither feature.
//!
//! The app never answers for the user (`requests`): a permission request or a question
//! ([`Update::PermissionRequested`](gargouille_model::agent::Update::PermissionRequested),
//! [`Update::QuestionAsked`](gargouille_model::agent::Update::QuestionAsked)) waits until the
//! user answers it ([`Connection::answer_permission`], [`Connection::answer_question`]), checked
//! first, until the agent withdraws it, or until the session stops, which answers it
//! "cancelled" (over v1, cancelling the turn too). The client advertises question forms (over v1
//! also plans, sub-agents, notices, compactions and boolean config options, which v2 needs no
//! capability for) only: no URL questions, no file system, no terminal: a sign-in method run in
//! a terminal is reported, never run (`auth.terminal` is not advertised).
//!
//! Over v2 a prompt's answer is the inserted message's id: the turn's end is the agent's idle
//! state, with its stop reason and error; the agent's echo of the user's prompt is not given on
//! (the app keeps the prompt as sent). Whole messages replace a message's text, content
//! appended to a tool call follows its content, diffs are files changed with a patch, a
//! permission request has its own words and may be about a command.
//!
//! A session is opened with directories besides its folder and a system prompt when the agent
//! takes them ([`SessionSetup`]); reattached with `session/resume` (never `session/load`, which
//! ACP v2 removes), closed with `session/close` (`-32002` counts as closed), deleted with
//! `session/delete`, and the agent's sessions listed with `session/list` (every page; cursors are
//! never kept), each only when the agent advertised it.
//!
//! A session's config options come with it and with each change the agent tells
//! ([`Update::ConfigOptions`](gargouille_model::agent::Update::ConfigOptions));
//! [`Connection::set_config_option`] sets one, checked against what is offered first. Session
//! modes are not used. Cancelling a turn reports its unfinished tool calls cancelled at once.
//!
//! Sub-agents (ACP `subagents`): a child session an agent announces on one of its sessions
//! ([`Update::Subagent`](gargouille_model::agent::Update::Subagent)) speaks for itself, with its
//! own id; its requests go to the user attributed to it. Nothing is sent for it but a cancel
//! while its parent says it may be ([`Connection::cancel_subagent`]): prompting, closing,
//! resuming, deleting it, setting its config options or cancelling it as a turn is refused,
//! unsent. Its parent's resume forgets what it allowed until told again. Cancelling a parent's
//! turn leaves its children to the agent: their requests are answered "cancelled" once the agent
//! tells their work cancelled.
//!
//! Background work (ACP v2 only: an agent speaking v1 has none): each state the agent tells
//! carries the list of what runs independently of the foreground work
//! ([`Update::Background`](gargouille_model::agent::Update::Background): given on once the agent
//! reported one, when it changes; `None` when it stops reporting, never "nothing runs"); tool
//! calls outlive their turn, the agent's terminals are shown (their bytes decoded chunk by chunk).
//! A turn still ends at the agent's idle state. Cancelling a turn leaves the listed work running
//! (none of it marked cancelled); [`Connection::cancel_tool_call`] and
//! [`Connection::cancel_terminal`] stop one item, only while it allows it, the agent's final
//! status or exit status confirming; closing a session stops all of it (what it listed and did
//! not end is told stopped once the agent answered). Work not listed is never told abandoned.
//!
//! A prompt is [`PromptContent`](gargouille_model::agent::PromptContent) blocks: text and resource
//! links for any agent, images, audio and embedded resources only for one that advertised them
//! (`promptCapabilities`). The v1 adapter checks the whole prompt before anything is sent and
//! refuses it, naming the blocks the agent does not take ([`PromptError`]): the turn does not
//! start. Binary data goes as base64, as ACP says.
//!
//! Over ACP v2 only, the agent's sign-in state and accounts (`auth/status`) and its LLM providers
//! (`providers/list`) are asked right after `initialize`, each only when the agent advertised it
//! (`auth.status`, `providers`), and reported
//! ([`AgentReport::sign_in_status`](gargouille_model::agent::AgentReport::sign_in_status),
//! [`AgentReport::providers`](gargouille_model::agent::AgentReport::providers)); its changes of
//! state come as [`Update::SignInStatus`](gargouille_model::agent::Update::SignInStatus), about no
//! session. An agent speaking v1 is asked neither, even advertising them: new features are v2's.
//! [`Connection::set_provider`] sets a provider it listed (`providers/set`: the form, base URL and
//! whole header map), as the client must after each start, before any session; the agent's
//! failure is [`AgentFailure::ProviderRefused`]. Accounts are for display only, never logged; a
//! header's value is never logged nor in an error.
//!
//! What goes wrong is an [`AgentFailure`]: the program not installed, a sign-in required
//! (`-32000`), an unknown session (`-32002`), another protocol version, a provider refused, the
//! process crashed (with the end of its standard error), or anything else with the agent's code and
//! message.

mod connection;
mod process;
#[cfg(feature = "recorder")]
pub mod recorder;
#[cfg(any(feature = "test-support", feature = "recorder"))]
pub mod recording;
#[cfg(feature = "test-support")]
pub mod replay;
mod requests;
mod stderr;
mod v1;
mod v2;
mod wire;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub use connection::Connection;
use gargouille_model::agent::{AgentFailure, AnswerError, ConfigError, PromptError, RequestId};

/// How to start an agent: a program speaking ACP on its standard input and output. Its `Debug`
/// names its variables, never their values: one may be a secret read from the keychain.
#[derive(Clone, PartialEq, Eq)]
pub struct AgentCommand {
    /// The program, a path or a name looked up on `PATH`.
    pub program: PathBuf,
    /// Its arguments.
    pub args: Vec<String>,
    /// Environment variables added to the app's.
    pub env: Vec<(String, String)>,
}

impl std::fmt::Debug for AgentCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentCommand")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env", &self.env.iter().map(|(name, _)| name).collect::<Vec<_>>())
            .finish()
    }
}

/// What a session is opened or resumed with besides its folder. Only what the agent takes may be
/// given: [`AgentReport::sessions`](gargouille_model::agent::AgentReport::sessions) says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSetup {
    /// Directories the agent may work in besides the folder (ACP `additionalDirectories`), in
    /// order: on a resume, the whole list again.
    pub additional_directories: Vec<PathBuf>,
    /// Instructions for the session (ACP `systemPrompt`, `append`, one text block); blank is
    /// none. Only text the app trusts.
    pub system_prompt: Option<String>,
}

/// What can go wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The agent failed, as the user is told: not installed, signed out, crashed…
    #[error(transparent)]
    Failure(#[from] AgentFailure),
    /// The agent's processes could not be ended.
    #[error("cannot stop the agent: {0}")]
    Kill(#[source] gargouille_sandbox::Error),
    /// The agent was stopped.
    #[error("the agent stopped")]
    Stopped,
    /// No such request waits: never asked, or closed.
    #[error("no {0} waits for an answer")]
    UnknownRequest(RequestId),
    /// The answer does not fit what was asked: nothing was sent.
    #[error("the answer is refused: {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    Answer(Vec<AnswerError>),
    /// The session does not offer this config option, or this value for it: nothing was sent.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The prompt is not sent: it holds what the agent does not take, a block ACP does not allow,
    /// or more than Gargouille's limits. Nothing was sent.
    #[error(transparent)]
    Prompt(#[from] PromptError),
}

impl Error {
    /// `Other`, without a code: something went wrong on this side.
    pub(crate) fn other(message: impl std::fmt::Display) -> Self {
        Self::Failure(AgentFailure::Other {
            code: None,
            message: message.to_string(),
        })
    }
}

/// An agent result.
pub type Result<T> = std::result::Result<T, Error>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
