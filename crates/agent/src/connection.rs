//! One agent: its ACP connection, what it said about itself, its sessions and turns, its process.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gargouille_model::agent::{
    AgentFailure, AgentProvider, AgentReport, AgentSession, CloseReason, ConfigError, ConfigOption, ConfigValue, Event,
    PermissionAnswer, PromptContent, ProviderForm, ProviderSetting, QuestionAnswer, RequestId, SessionId, SignInKind,
    SignInStatus, StopReason, TurnError,
};
use gargouille_sandbox::{GRACE, Process};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::process;
use crate::requests::{Answer, OnEvent, Requests};
use crate::stderr::StderrTail;
use crate::wire::Wire;
use crate::{AgentCommand, Error, Result, SessionSetup, lock};

/// How long `stop` waits for the agent to close each session.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// How many pages of `session/list` are read at most: an agent paging forever is not followed.
const LIST_PAGES: usize = 1000;

/// One agent, connected and initialised.
///
/// [`Connection::stop`] closes its sessions and ends its process and every process it started.
/// Dropping it without stopping it kills them all at once. Either answers what still waits for the
/// user "cancelled".
pub struct Connection {
    wire: Wire,
    requests: Arc<Requests>,
    report: AgentReport,
    /// The sessions opened, closed by `stop`.
    sessions: Mutex<Vec<SessionId>>,
    /// The sessions whose turn was cancelled.
    cancelled: Mutex<HashSet<SessionId>>,
    /// The agent's process, when it runs as one.
    process: tokio::sync::Mutex<Option<Running>>,
    /// `stop` was called: the end of the connection is not a crash.
    stopping: AtomicBool,
}

/// The agent's process, wherever it runs, and the end of its standard error.
struct Running {
    process: Box<dyn gargouille_sandbox::Running>,
    stderr: StderrTail,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Starts `command` in `folder` and initialises ACP with it, as [`Connection::over`].
    ///
    /// # Errors
    ///
    /// [`AgentFailure::NotInstalled`] when the program cannot be found; another failure when it
    /// cannot start, or does not initialise.
    pub async fn spawn(
        command: &AgentCommand,
        folder: &Path,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let program = command.program.display().to_string();
        let mut process = tokio::process::Command::new(&command.program);
        process
            .args(&command.args)
            .envs(command.env.iter().map(|(name, value)| (name, value)))
            .current_dir(folder);
        let process = process::spawn(process).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::Failure(AgentFailure::NotInstalled {
                    command: program.clone(),
                })
            } else {
                Error::other(format!("cannot start {program}: {error}"))
            }
        })?;
        Self::over(process, program, on_event).await
    }

    /// Initialises ACP with the agent running as `process`, in whatever sandbox: the connection's
    /// to end from now on. Its standard error goes to the log as `program`'s; its last lines are
    /// told if it crashes.
    ///
    /// Each update the agent streams is given to `on_event`, in order, before the turn it belongs
    /// to ends; so is each permission request and question, which waits for
    /// [`Connection::answer_permission`] or [`Connection::answer_question`]. `on_event` runs on the
    /// connection's dispatch loop: it must not block.
    ///
    /// # Errors
    ///
    /// When it does not initialise; [`AgentFailure::Crashed`] when it ended instead.
    pub async fn over(
        process: Process,
        program: String,
        on_event: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let mut running = Running {
            process: process.running,
            stderr: StderrTail::read(process.stderr, program),
        };
        match Self::connect(process.stdout, process.stdin, on_event).await {
            Ok(connection) => {
                *connection.process.lock().await = Some(running);
                Ok(connection)
            }
            // Dropped, which kills the process.
            Err(error) => Err(crashed(&mut running, error).await),
        }
    }

    /// Initialises ACP with an agent writing to `reader` and reading from `writer`: a process's
    /// pipes, or an in-process pipe in tests. It asks for v2: an agent answering 2 is spoken to in
    /// v2, one answering 1 in v1 (deprecated: [`AgentReport::deprecated_protocol`]), on the same
    /// connection. `on_event` as in [`Connection::over`].
    ///
    /// [`AgentReport::deprecated_protocol`]: gargouille_model::agent::AgentReport::deprecated_protocol
    ///
    /// # Errors
    ///
    /// When the agent does not initialise, or answers another protocol version
    /// ([`AgentFailure::UnsupportedVersion`]); what it asked meanwhile is closed
    /// ([`CloseReason::Stopped`]).
    pub async fn connect<R, W>(reader: R, writer: W, on_event: impl Fn(Event) + Send + Sync + 'static) -> Result<Self>
    where
        R: AsyncRead + Send + 'static,
        W: AsyncWrite + Send + 'static,
    {
        let on_event: OnEvent = Arc::new(on_event);
        let requests = Requests::new(on_event);
        let (wire, report) = match Wire::connect(reader, writer, Arc::clone(&requests)).await {
            Ok(connected) => connected,
            Err(error) => {
                // What it asked while initialising: nothing can answer it any more.
                requests.close_all(CloseReason::Stopped);
                return Err(error);
            }
        };
        // Nothing can answer them any more.
        let terminated = wire.on_terminated();
        let on_end = Arc::clone(&requests);
        tokio::spawn(async move {
            terminated.await;
            on_end.close_all(CloseReason::Stopped);
        });
        Ok(Self {
            wire,
            requests,
            report,
            sessions: Mutex::new(Vec::new()),
            cancelled: Mutex::new(HashSet::new()),
            process: tokio::sync::Mutex::new(None),
            stopping: AtomicBool::new(false),
        })
    }

    /// What the agent said about itself when initialised: who it is, what it can do, how to sign
    /// in.
    #[must_use]
    pub fn report(&self) -> &AgentReport {
        &self.report
    }

    /// Signs in with `method`, one of the agent's own ([`SignInKind::Agent`]). A method run in a
    /// terminal is never sent: the user runs it.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] for a method the agent did not advertise, or one run in a
    /// terminal; the agent's failure when it refuses.
    pub async fn sign_in(&self, method: &str) -> Result<()> {
        match self.report.sign_in.iter().find(|advertised| advertised.id == method) {
            Some(advertised) if advertised.kind == SignInKind::Agent => {
                let signed_in = self.wire.authenticate(method).await;
                self.explain(signed_in).await
            }
            Some(_) => Err(unsupported(format!(
                "signing in with {method:?} here: run it in a terminal"
            ))),
            None => Err(unsupported(format!("a sign-in method {method:?}"))),
        }
    }

    /// Signs out, when the agent advertised it can.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when it did not; the agent's failure when it refuses.
    pub async fn sign_out(&self) -> Result<()> {
        if !self.report.sign_out {
            return Err(unsupported("signing out"));
        }
        let signed_out = self.wire.logout().await;
        self.explain(signed_out).await
    }

    /// Asks the agent again whether it is signed in, and its accounts (`auth/status`): after
    /// signing in, say. [`AgentReport::sign_in_status`] has its answer at `initialize`; its
    /// changes come as [`Update::SignInStatus`](gargouille_model::agent::Update::SignInStatus).
    /// The accounts are for display only: never logged, never an identifier.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent did not advertise `auth.status`, or speaks ACP
    /// v1 (deprecated: new features are v2's only): nothing is sent. The agent's failure.
    pub async fn sign_in_status(&self) -> Result<SignInStatus> {
        if self.report.sign_in_status.is_none() {
            return Err(self.not_advertised("telling its sign-in state"));
        }
        let status = self.wire.sign_in_status().await;
        self.explain(status).await
    }

    /// Asks the agent again for its LLM providers (`providers/list`): where each sends requests
    /// now, never its headers. [`AgentReport::providers`] has them as at `initialize`.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent did not advertise `providers`, or speaks ACP
    /// v1 (deprecated): nothing is sent. The agent's failure.
    pub async fn list_providers(&self) -> Result<Vec<AgentProvider>> {
        if self.report.providers.is_none() {
            return Err(self.not_advertised("listing LLM providers"));
        }
        let providers = self.wire.list_providers().await;
        self.explain(providers).await
    }

    /// Sets provider [`ProviderSetting::provider`] of the agent (`providers/set`): its API form,
    /// base URL and whole header map, replacing what it had. The agent keeps it for its process
    /// only: it is set again each time the agent starts, before any session. The agent may check
    /// the provider meanwhile (its models listed, for one): this resolves once it answered. The
    /// headers' values are never logged, nor in an error.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent did not advertise `providers` (or speaks ACP
    /// v1, deprecated), did not list the provider at `initialize`, the provider does not take the
    /// form, or the form is one of a later version ([`ProviderForm::Other`]): nothing is sent. [`AgentFailure::ProviderRefused`] when the agent refuses it or
    /// cannot use it (its gateway unreachable, failing, or not answering in time, say): the
    /// provider is not set. Another failure when the agent stopped.
    pub async fn set_provider(&self, setting: &ProviderSetting) -> Result<()> {
        let Some(providers) = &self.report.providers else {
            return Err(self.not_advertised("setting an LLM provider"));
        };
        let provider = providers
            .iter()
            .find(|provider| provider.id == setting.provider)
            .ok_or_else(|| unsupported(format!("an LLM provider {:?}: it does not list it", setting.provider)))?;
        // A form of a later version is shown, never set: what it means is not known here.
        if matches!(setting.form, ProviderForm::Other(_)) || !provider.forms.contains(&setting.form) {
            return Err(unsupported(format!(
                "the API form {} for LLM provider {:?}",
                setting.form, setting.provider
            )));
        }
        let set = self.wire.set_provider(setting).await;
        self.explain(set).await
    }

    /// `what` is not advertised: unsupported, or ACP v2's only for an agent speaking v1.
    fn not_advertised(&self, what: &str) -> Error {
        if self.report.deprecated_protocol() {
            crate::wire::v2_only(what)
        } else {
            unsupported(what)
        }
    }

    /// Opens a session in `folder`, with nothing else ([`SessionSetup::default`]): as
    /// [`Connection::open_session`].
    ///
    /// # Errors
    ///
    /// As [`Connection::open_session`].
    pub async fn new_session(&self, folder: &Path) -> Result<SessionId> {
        self.open_session(folder, &SessionSetup::default()).await
    }

    /// Opens a session in `folder` (`session/new`), with `setup`'s directories and system prompt
    /// when given. The config options the agent answered with are given to `on_event`
    /// ([`Update::ConfigOptions`]) before this resolves.
    ///
    /// [`Update::ConfigOptions`]: gargouille_model::agent::Update::ConfigOptions
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] for directories or a system prompt the agent does not take
    /// (nothing is sent); when the agent refuses ([`AgentFailure::SignInRequired`] when signed
    /// out), or stopped.
    pub async fn open_session(&self, folder: &Path, setup: &SessionSetup) -> Result<SessionId> {
        let folder = std::path::absolute(folder).map_err(Error::other)?;
        let (directories, system_prompt) = self.setup(setup)?;
        let session = self
            .wire
            .new_session(&folder, directories, system_prompt.as_deref())
            .await;
        let session = self.explain(session).await?;
        lock(&self.sessions).push(session.clone());
        Ok(session)
    }

    /// Reattaches to `session`, opened before (here or by another client), in `folder`
    /// (`session/resume`; never `session/load`): the agent does not replay it. `setup` gives the
    /// whole list of directories besides the folder, and the system prompt the session was opened
    /// with, when the agent took one: ACP asks for the same again. The config options the agent
    /// answered with are given to `on_event` before this resolves.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent does not resume sessions, or does not take
    /// what `setup` gives (nothing is sent); [`AgentFailure::UnknownSession`] when it does not know
    /// the session (`-32002`); another failure when it refuses, or stopped.
    pub async fn resume_session(&self, session: &SessionId, folder: &Path, setup: &SessionSetup) -> Result<()> {
        self.not_a_child(session, "resuming")?;
        if !self.report.sessions.resume {
            return Err(unsupported("resuming sessions"));
        }
        let folder = std::path::absolute(folder).map_err(Error::other)?;
        let (directories, system_prompt) = self.setup(setup)?;
        // What its children allowed is not current any more: what the agent tells from now on is.
        self.requests.root(session);
        self.requests.forget_children(session);
        let resumed = self
            .wire
            .resume_session(session, &folder, directories, system_prompt.as_deref())
            .await;
        if let Err(error) = self.explain(resumed).await {
            // What it told during the request is not current either.
            self.requests.forget_children(session);
            return Err(error);
        }
        let mut sessions = lock(&self.sessions);
        if !sessions.contains(session) {
            sessions.push(session.clone());
        }
        Ok(())
    }

    /// What of `setup` is sent: absolute directories, a system prompt that is not blank; refused
    /// when the agent does not take it.
    fn setup(&self, setup: &SessionSetup) -> Result<(Vec<std::path::PathBuf>, Option<String>)> {
        let supports = self.report.sessions;
        if !setup.additional_directories.is_empty() && !supports.additional_directories {
            return Err(unsupported("additional directories"));
        }
        let directories = setup
            .additional_directories
            .iter()
            .map(std::path::absolute)
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(Error::other)?;
        let system_prompt = setup
            .system_prompt
            .as_deref()
            .filter(|prompt| !prompt.trim().is_empty())
            .map(str::to_owned);
        if system_prompt.is_some() && !supports.system_prompt {
            return Err(unsupported("a system prompt"));
        }
        Ok((directories, system_prompt))
    }

    /// Closes `session` (`session/close`): the agent ends its work on it and frees it, its
    /// background work included. What it still asks is answered "cancelled" first
    /// ([`CloseReason::Stopped`]). A session the agent does not know (`-32002`) counts as closed.
    /// Once closed, what it and its sub-agents last listed as background work and did not end is
    /// told stopped (ACP v2): tool calls cancelled, terminals exited (nothing known of how), the
    /// list emptied; the agent need not tell it. The agent keeps running.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent does not close sessions (nothing is sent);
    /// when it refuses, or stopped.
    pub async fn close_session(&self, session: &SessionId) -> Result<()> {
        self.not_a_child(session, "closing")?;
        if !self.report.sessions.close {
            return Err(unsupported("closing sessions"));
        }
        lock(&self.sessions).retain(|open| open != session);
        // Its work ends: nothing it asked can be answered any more.
        let tree = self.requests.session_ended(session);
        let closed = self.wire.close_session(session).await;
        let closed = match self.explain(closed).await {
            Err(Error::Failure(AgentFailure::UnknownSession { .. })) => Ok(()),
            closed => closed,
        };
        self.closed(&tree, closed.is_ok());
        closed
    }

    /// The sessions of a tree were closed (`closed`: the agent answered), or not: what they
    /// listed as background work and did not end is told stopped, as ACP asks after a close (the
    /// agent need not tell it); then forgotten.
    fn closed(&self, tree: &[SessionId], closed: bool) {
        if closed {
            self.requests.work_stopped(tree);
        } else {
            self.requests.forget_work(tree);
        }
    }

    /// Deletes `session` at the agent (`session/delete`): it no longer lists it. A session the
    /// agent does not know (`-32002`) counts as deleted.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent does not delete sessions (nothing is sent);
    /// when it refuses, or stopped.
    pub async fn delete_session(&self, session: &SessionId) -> Result<()> {
        self.not_a_child(session, "deleting")?;
        if !self.report.sessions.delete {
            return Err(unsupported("deleting sessions"));
        }
        lock(&self.sessions).retain(|open| open != session);
        let tree = self.requests.session_ended(session);
        self.requests.forget_work(&tree);
        let deleted = self.wire.delete_session(session).await;
        match self.explain(deleted).await {
            Err(Error::Failure(AgentFailure::UnknownSession { .. })) => Ok(()),
            deleted => deleted,
        }
    }

    /// The agent's sessions (`session/list`), in `folder` only when given, every page read: a
    /// page's cursor is only passed to the next request, never kept, and a page without one is
    /// the last. Their directories are as the agent reports them, never merged with others.
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the agent does not list sessions (nothing is sent); when
    /// it refuses, or stopped.
    pub async fn list_sessions(&self, folder: Option<&Path>) -> Result<Vec<AgentSession>> {
        if !self.report.sessions.list {
            return Err(unsupported("listing sessions"));
        }
        let folder = folder.map(std::path::absolute).transpose().map_err(Error::other)?;
        let mut sessions = Vec::new();
        let mut cursor = None;
        for _ in 0..LIST_PAGES {
            let page = self.wire.list_sessions(folder.as_deref(), cursor.clone()).await;
            let (listed, next) = self.explain(page).await?;
            sessions.extend(listed);
            // The same cursor again would loop: the agent is done.
            match next {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => return Ok(sessions),
            }
        }
        tracing::warn!("the agent lists more than {LIST_PAGES} pages of sessions: the rest is not read");
        Ok(sessions)
    }

    /// Resolves once the connection ended: stopped, or the agent's process gone. Holds nothing of
    /// the connection.
    pub fn ended(&self) -> impl Future<Output = ()> + Send + 'static {
        self.wire.on_terminated()
    }

    /// `session`'s config options, as the agent last told them; none before it did.
    #[must_use]
    pub fn config_options(&self, session: &SessionId) -> Vec<ConfigOption> {
        self.requests.config_options(session).unwrap_or_default()
    }

    /// Sets config option `id` of `session` to `value`: a value id the select offers, a boolean
    /// for a boolean. The agent answers with every option, since one may change others: they are
    /// given to `on_event` ([`Update::ConfigOptions`](gargouille_model::agent::Update::ConfigOptions)) and returned.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] when the session has no such option or it does not take `value`: nothing
    /// is sent; the agent's failure when it refuses.
    pub async fn set_config_option(
        &self,
        session: &SessionId,
        id: &str,
        value: ConfigValue,
    ) -> Result<Vec<ConfigOption>> {
        self.not_a_child(session, "setting a config option of")?;
        self.config_options(session)
            .iter()
            .find(|option| option.id == id)
            .ok_or_else(|| ConfigError::UnknownOption(id.to_owned()))?
            .check(&value)?;
        let options = self.wire.set_config_option(session, id, value).await;
        self.explain(options).await
    }

    /// Sends `prompt` to `session`; resolves when the turn ends, after its updates were given to
    /// `on_event`. The session's state is given too: [`SessionState::Running`] first,
    /// [`SessionState::RequiresAction`] while the turn waits for the user, then
    /// [`SessionState::Idle`] with the stop reason, [`StopReason::Error`] (and the error) when the
    /// turn failed. Over ACP v2 the agent tells the states, and the turn ends at its first idle
    /// state once it told the work running or answered the prompt; over v1 they are inferred.
    ///
    /// The prompt is checked first, whole ([`PromptSupport::accepts`] with what the agent
    /// advertised): one holding a block the agent does not take (an image, audio, an embedded
    /// resource it did not advertise), a block ACP does not allow, or more than Gargouille's
    /// limits is refused before anything is sent, and the turn does not start (no state given).
    ///
    /// [`SessionState::Running`]: gargouille_model::agent::SessionState::Running
    /// [`SessionState::RequiresAction`]: gargouille_model::agent::SessionState::RequiresAction
    /// [`SessionState::Idle`]: gargouille_model::agent::SessionState::Idle
    /// [`PromptSupport::accepts`]: gargouille_model::agent::PromptSupport::accepts
    ///
    /// # Errors
    ///
    /// [`Error::Prompt`] for a prompt refused (nothing is sent); when the agent fails the turn
    /// ([`AgentFailure::Crashed`] when its process ended), or stopped. A cancelled turn is not an
    /// error.
    pub async fn prompt(&self, session: &SessionId, prompt: &[PromptContent]) -> Result<StopReason> {
        self.not_a_child(session, "prompting")?;
        let prompt = self.wire.prompt_request(session, prompt)?;
        lock(&self.cancelled).remove(session);
        self.requests.turn_started(session);
        let result = self.wire.prompt(session, prompt).await;
        let result = self.explain(result).await;
        let cancelled = lock(&self.cancelled).remove(session);
        let stop_reason = match &result {
            Ok(stop_reason) => *stop_reason,
            // An agent may fail a cancelled turn instead of ending it: it ended all the same.
            Err(Error::Failure(AgentFailure::Other { .. })) if cancelled => StopReason::Cancelled,
            Err(_) => StopReason::Error,
        };
        let error = match &result {
            Err(Error::Failure(AgentFailure::Other {
                code: Some(code),
                message,
            })) if stop_reason == StopReason::Error => Some(TurnError {
                code: *code,
                message: message.clone(),
            }),
            _ => None,
        };
        self.requests.turn_ended(session, stop_reason, error);
        match result {
            Err(error) if stop_reason == StopReason::Error => Err(error),
            _ => Ok(stop_reason),
        }
    }

    /// Sends `text`, one text block, to `session`: as [`Connection::prompt`].
    ///
    /// # Errors
    ///
    /// As [`Connection::prompt`].
    pub async fn prompt_text(&self, session: &SessionId, text: &str) -> Result<StopReason> {
        self.prompt(session, &[PromptContent::Text(text.to_owned())]).await
    }

    /// Asks the agent to end `session`'s current turn: its prompt resolves with
    /// [`StopReason::Cancelled`]. Updates sent until then still arrive.
    ///
    /// Over ACP v2, `session/cancel` is sent and each tool call of the turn not yet ended is told
    /// [`ToolStatus::Cancelled`] (a hint: what the agent tells about it afterwards still
    /// arrives), but background work: a tool call in the session's latest background list, or
    /// showing a listed terminal, keeps running (and while the list is not known, after the agent
    /// stopped giving it, none is told cancelled); the agent withdraws what it no longer needs
    /// ([`CloseReason::Withdrawn`]) and tells the turn idle, `cancelled`. Over ACP v1 (deprecated), as v1 asks: `session/cancel`
    /// is sent, then every request of the session still waiting for the user is answered
    /// "cancelled" (a question `cancel`) and closed ([`CloseReason::TurnCancelled`]), and its tool
    /// calls told cancelled likewise; a request arriving meanwhile or later in the turn is
    /// answered "cancelled" unseen.
    ///
    /// [`ToolStatus::Cancelled`]: gargouille_model::agent::ToolStatus::Cancelled
    ///
    /// # Errors
    ///
    /// When the agent stopped.
    pub fn cancel(&self, session: &SessionId) -> Result<()> {
        self.not_a_child(session, "cancelling the turn of")?;
        lock(&self.cancelled).insert(session.clone());
        self.requests.cancel_turn(session, || self.wire.cancel(session))
    }

    /// Cancels the work of sub-agent `child` (`session/cancel` naming it), only while its parent
    /// says it may be ([`SubagentCapabilities::cancel`]): the agent then tells it idle,
    /// `cancelled`. Its parent's turn goes on. As for a turn, what the child asks and still waits
    /// is answered "cancelled" and closed, and its tool calls not yet ended told cancelled.
    ///
    /// [`SubagentCapabilities::cancel`]: gargouille_model::agent::SubagentCapabilities::cancel
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] for a session that is not a child announced here, or one
    /// that may not be cancelled (now: a resume of its parent forgets it until told again):
    /// nothing is sent. When the agent stopped.
    pub fn cancel_subagent(&self, child: &SessionId) -> Result<()> {
        self.requests.cancel_child(child, || self.wire.cancel(child))
    }

    /// Cancels tool call `id` of `session` (one opened here, or a sub-agent's) on its own, without
    /// cancelling the rest of its work (ACP v2 `tool_call/cancel`), only while the tool call
    /// allows it ([`ToolCapabilities::cancel`]) and has not ended. Resolves once the agent
    /// accepted: the tool call's final status, when the agent tells it, says it stopped (usually
    /// cancelled; completed or failed when it finished first). Nothing is marked here.
    ///
    /// [`ToolCapabilities::cancel`]: gargouille_model::agent::ToolCapabilities::cancel
    ///
    /// # Errors
    ///
    /// [`AgentFailure::Unsupported`] when the tool call does not allow it (now), has ended, is not
    /// known, or the agent speaks ACP v1 (deprecated: no background work): nothing is sent. The
    /// agent's refusal (`-32602`: it ended meanwhile, say), or when it stopped.
    pub async fn cancel_tool_call(&self, session: &SessionId, id: &str) -> Result<()> {
        if !self.requests.may_cancel_tool_call(session, id) {
            return Err(unsupported(format!(
                "cancelling tool call {id:?} of {session}: it does not allow it now"
            )));
        }
        let cancelled = self.wire.cancel_tool_call(session, id).await;
        self.explain(cancelled).await
    }

    /// Stops the process of terminal `id` of `session` (one opened here, or a sub-agent's): ACP v2
    /// `terminal/cancel`, only while the terminal allows it ([`TerminalCapabilities::cancel`])
    /// and has not exited. Resolves once the agent accepted: the terminal's exit status, when the
    /// agent tells it, says it stopped. Its output stays.
    ///
    /// [`TerminalCapabilities::cancel`]: gargouille_model::agent::TerminalCapabilities::cancel
    ///
    /// # Errors
    ///
    /// As [`Connection::cancel_tool_call`].
    pub async fn cancel_terminal(&self, session: &SessionId, id: &str) -> Result<()> {
        if !self.requests.may_cancel_terminal(session, id) {
            return Err(unsupported(format!(
                "stopping terminal {id:?} of {session}: it does not allow it now"
            )));
        }
        let cancelled = self.wire.cancel_terminal(session, id).await;
        self.explain(cancelled).await
    }

    /// Refuses what may not be sent for a sub-agent's session: only its parent's agent drives
    /// it.
    fn not_a_child(&self, session: &SessionId, what: &str) -> Result<()> {
        if self.requests.is_child(session) {
            return Err(unsupported(format!("{what} {session}: a sub-agent's session")));
        }
        Ok(())
    }

    /// Answers permission request `id` with the user's `answer`; it closes
    /// ([`CloseReason::Answered`]), and its session is `Running` again when nothing else waits.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownRequest`] when no such request waits (never asked, or closed);
    /// [`Error::Answer`] when the option was not offered: nothing is sent.
    pub fn answer_permission(&self, id: RequestId, answer: PermissionAnswer) -> Result<()> {
        self.requests.answer(id, Answer::Permission(answer))
    }

    /// Answers question `id` with the user's `answer`, as [`Connection::answer_permission`].
    ///
    /// # Errors
    ///
    /// [`Error::UnknownRequest`] when no such question waits; [`Error::Answer`] with every
    /// problem, by field, when an accepted answer does not fit the form
    /// ([`Question::check`](gargouille_model::agent::Question::check)): nothing is sent.
    pub fn answer_question(&self, id: RequestId, answer: QuestionAnswer) -> Result<()> {
        self.requests.answer(id, Answer::Question(answer))
    }

    /// Answers request `id` "cancelled" and closes it ([`CloseReason::Refused`]) when it is not to
    /// be shown to the user: it names a session its agent never announced. Not an answer for the
    /// user, who never sees it; nothing happens to a request no longer waiting.
    pub fn dismiss(&self, id: RequestId) {
        self.requests.dismiss(id);
    }

    /// Answers what still waits for the user "cancelled" ([`CloseReason::Stopped`]), closes the
    /// sessions (when the agent can), closes the agent's input and gives it two seconds to exit,
    /// then ends every process it started; resolves once they all ended.
    ///
    /// # Errors
    ///
    /// When the processes cannot be signalled.
    pub async fn stop(&self) -> Result<()> {
        self.stopping.store(true, Ordering::Relaxed);
        self.requests.close_all(CloseReason::Stopped);
        if self.report.sessions.close {
            let sessions = std::mem::take(&mut *lock(&self.sessions));
            for session in sessions {
                let tree = self.requests.tree(&session);
                let closed = tokio::time::timeout(CLOSE_WAIT, self.wire.close_session(&session)).await;
                // A session the agent does not know (`-32002`) counts as closed, as in
                // `close_session`.
                let closed = matches!(
                    closed,
                    Ok(Ok(()) | Err(Error::Failure(AgentFailure::UnknownSession { .. })))
                );
                if !closed {
                    tracing::debug!(%session, "the agent did not close the session");
                }
                self.closed(&tree, closed);
            }
        }
        self.wire.end();
        let _ = tokio::time::timeout(GRACE, self.wire.terminated()).await;
        let running = self.process.lock().await.take();
        if let Some(running) = running {
            running.process.stop().await.map_err(Error::Kill)?;
        }
        Ok(())
    }

    /// `result`, its end of the connection told as a crash when the agent's process ended by
    /// itself.
    async fn explain<T>(&self, result: Result<T>) -> Result<T> {
        match result {
            Err(Error::Stopped) if !self.stopping.load(Ordering::Relaxed) => {
                let mut running = self.process.lock().await;
                match running.as_mut() {
                    Some(running) => Err(crashed(running, Error::Stopped).await),
                    None => Err(Error::Stopped),
                }
            }
            result => result,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.requests.close_all(CloseReason::Stopped);
    }
}

/// `error`, as [`AgentFailure::Crashed`] when the connection ended because the process did.
async fn crashed(running: &mut Running, error: Error) -> Error {
    if !matches!(error, Error::Stopped) {
        return error;
    }
    let exit = match tokio::time::timeout(GRACE, running.process.ended()).await {
        Ok(Ok(exit)) => exit,
        Ok(Err(unknown)) => {
            tracing::warn!("how the agent ended is not known: {unknown}");
            return error;
        }
        // It runs on: its connection ended, not itself.
        Err(_) => return error,
    };
    AgentFailure::Crashed {
        status: exit.to_string(),
        stderr: running.stderr.last_lines(GRACE).await,
    }
    .into()
}

fn unsupported(what: impl Into<String>) -> Error {
    AgentFailure::Unsupported { what: what.into() }.into()
}
