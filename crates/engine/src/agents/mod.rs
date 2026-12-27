//! Coding agents: which ones there are (`agents.toml`), checking them, signing in and out, and
//! their sessions: one agent process per running session. What an agent asks the user waits for
//! their answer, routed back to it by request id.
//!
//! Sessions are stored ([`gargouille_store`]): each has Gargouille's own key, and its transcript
//! is written from what its agent publishes (`transcript`), so nothing depends on the agent
//! replaying it. A session is opened (`session/new`), reattached (`session/resume` when the agent
//! advertises it; never `session/load`), closed (`session/close` when advertised, then the agent
//! stopped) and deleted (here always; at the agent with `session/delete` when advertised, best
//! effort). A session whose agent cannot resume it stays as history: detached.
//!
//! A sub-agent an agent announces is stored as a session under its parent ([`Publish`] says who
//! may speak for which session), with its own transcript, usage and requests; nothing is sent for
//! it but a cancel it allows ([`cancel_subagent`]): it is never prompted, closed, resumed or
//! deleted on its own ([`Error::Subagent`]), and goes with its parent. Its background list, as its
//! parent mirrors it in an announcement, is its own only once that announcement is accepted. Its
//! activity is forgotten
//! when its parent is resumed (before `session/resume`: what the agent tells from then on is
//! current), detached or closed.
//!
//! A session's system prompt (`instructions`: Gargouille's instructions, the one it is started
//! with, else its agent's in `agents.toml`, and the items its first message is about) goes as
//! ACP's `systemPrompt` when its agent takes one, else before the text of its first prompt, once:
//! [`SystemPromptSent`] remembers how. The first message itself holds what the user gave, the
//! items as links (its chips).
//!
//! What a session's agent is given about items (`context`): a link to each one's page, and the
//! item itself, as text, when the agent takes embedded context. What the user does on an item
//! (`events`) is kept in the sessions about it, and told to their agents with the user's next
//! prompt.
//!
//! The config options the user sets (model, effort…) are remembered per agent in the store, and
//! set again on each new session of that agent while it offers them ([`remembered`]).
//!
//! - `attachments`: what the user attaches to a prompt (an image, a file), as the blocks the
//!   agent takes;
//! - `config`: `agents.toml` read, over Gargouille's own agents (`defaults.toml`);
//! - `context`: what an agent is given about items, bounded, the forge's text fenced;
//! - `events`: what the user does on an item, told in its sessions and to their agents;
//! - `file`: `agents.toml` changed in place;
//! - `instructions`: a session's system prompt, Gargouille's instructions first;
//! - `route`: an agent's provider of `providers.toml`, set on every start before any session;
//! - `transcript`: what agents tell, written to the store in order, in batches.
//!
//! Nothing here depends on which agent it is: what one needs is in its configuration.

mod attachments;
mod config;
pub(crate) mod context;
pub(crate) mod events;
mod file;
pub(crate) mod home;
pub(crate) mod instructions;
pub(crate) mod review;
mod route;
pub(crate) mod said;
mod transcript;
mod work;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use gargouille_agent::{AgentCommand, Connection, SessionSetup};
use gargouille_model::Timestamp;
use gargouille_model::agent::{
    AgentDeletion, AgentFailure, AgentSession, CheckedAgent, ConfigOption, ConfigValue, ConfiguredAgent, Event,
    FirstMessage, MAX_SUBAGENTS, PermissionAnswer, PromptContent, PromptSupport, QuestionAnswer, RequestId,
    SessionDraft, SessionEvent, SessionId, SessionKey, SessionStatus, SessionSummary, StartOptions, StopReason,
    SystemPromptSent, Update, Workplace,
};
use gargouille_store::NewSession;
use tokio::sync::broadcast;

pub(crate) use attachments::send;
pub use attachments::{LookedAt, look_at_file};
pub use config::{AGENTS_VERSION, AgentConfig, AgentsConfig, EnvValue, secret_account, valid_variable_name};
pub(crate) use context::item_context;
pub use context::{DETAILS_WAIT, MAX_CONTEXT_BYTES, MAX_ITEMS_EMBEDDED};
pub(crate) use events::Telling;
pub use file::{AgentsFile, NewAgent};
pub use review::MAX_REVIEW_COMMENTS_BYTES;
pub use route::agent_route;
pub(crate) use route::through_provider;
pub(crate) use transcript::Queue;

use crate::{Error, Result, Shared};

/// The running sessions, and the agent each request waiting for the user came from.
#[derive(Default)]
pub(crate) struct Sessions {
    running: Mutex<HashMap<SessionKey, Running>>,
    /// Kept up to date by the agents' events; weak, so an agent ends with its session.
    requests: Arc<Mutex<Routes>>,
    /// Each running session's registration, so that the end of a former agent does not detach a
    /// later one.
    generation: AtomicU64,
}

/// Each request's agent, set once it initialised (a request may arrive before).
type Routes = HashMap<RequestId, Agent>;

type Agent = Arc<OnceLock<Weak<Connection>>>;

/// A running session: its agent's connection, the agent's id in `agents.toml`, and its session.
#[derive(Clone)]
struct Running {
    connection: Arc<Connection>,
    agent: String,
    agent_session: SessionId,
    generation: u64,
    /// Its agent as configured when it started, and its secrets' revision then: compared with
    /// `agents.toml` and the revision now, whether it runs with old settings.
    launch: Launch,
    /// When its agent works, whoever asked it to.
    work: Arc<work::Work>,
}

/// What an agent was started with: its configuration, and the revision of its secrets' values
/// ([`Engine::secret_written`](crate::Engine::secret_written)).
#[derive(Clone)]
struct Launch {
    config: Arc<AgentConfig>,
    secrets: u64,
}

impl Sessions {
    fn running(&self, session: SessionKey) -> Option<Running> {
        self.lock().get(&session).cloned()
    }

    fn take(&self, session: SessionKey) -> Option<Running> {
        self.lock().remove(&session)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionKey, Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `session`'s agent works on its own, what its end compares with read.
    #[cfg(test)]
    pub(crate) fn follows_up(&self, session: SessionKey) -> bool {
        self.running(session).is_some_and(|running| running.work.follows_up())
    }

    /// How many sessions run.
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.lock().len()
    }

    /// The agent request `id` waits on.
    fn asking(&self, id: RequestId) -> Result<Arc<Connection>> {
        let agent = self
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned()
            .ok_or(Error::UnknownRequest(id))?;
        agent.get().and_then(Weak::upgrade).ok_or(Error::UnknownRequest(id))
    }
}

/// Session `key`'s running agent: [`Error::NotRunning`] when it is stored without one,
/// [`Error::Subagent`] when it is a sub-agent's (its tree's agent runs it, never on its own),
/// [`Error::UnknownSession`] when it is not stored.
async fn running(shared: &Shared, key: SessionKey) -> Result<Running> {
    if let Some(running) = shared.sessions.running(key) {
        return Ok(running);
    }
    top_level(shared, key).await?;
    Err(Error::NotRunning(key))
}

/// Stored session `key`, when it is not a sub-agent's: [`Error::Subagent`] for one, nothing being
/// sent for it but a cancel it allows.
async fn top_level(shared: &Shared, key: SessionKey) -> Result<SessionSummary> {
    let summary = summary(shared, key).await?;
    if summary.parent.is_some() {
        return Err(Error::Subagent(key));
    }
    Ok(summary)
}

/// Stored session `key`; [`Error::UnknownSession`] when it is not stored.
async fn summary(shared: &Shared, key: SessionKey) -> Result<SessionSummary> {
    shared
        .store(move |store| store.read(|r| r.session(key)))
        .await?
        .ok_or(Error::UnknownSession(key))
}

/// Writes with `write` and publishes what changed.
pub(crate) async fn written<T: Send + 'static>(
    shared: &Shared,
    write: impl FnOnce(&mut gargouille_store::Writer<'_>) -> gargouille_store::Result<T> + Send + 'static,
) -> Result<T> {
    let (value, commit) = shared.store(move |store| store.write(write)).await?;
    shared.publish(commit);
    Ok(value)
}

/// Every configured agent, whether its program is found, and how many of its sessions run with
/// old settings.
pub(crate) fn list(shared: &Shared) -> Vec<ConfiguredAgent> {
    let config = shared.agents();
    let running: Vec<Running> = shared.sessions.lock().values().cloned().collect();
    config
        .agents
        .iter()
        .map(|agent| ConfiguredAgent {
            id: agent.id.clone(),
            name: agent.name.clone(),
            command: agent.command.clone(),
            installed: shared.programs.find(&agent.command).is_some(),
            is_default: config.default.as_ref() == Some(&agent.id),
            built_in: agent.built_in,
            provider: agent.provider.clone(),
            outdated_sessions: running
                .iter()
                .filter(|running| {
                    running.agent == agent.id
                        && (!running.launch.config.starts_like(agent)
                            || running.launch.secrets != shared.secret_revision(&agent.id))
                })
                .count(),
        })
        .collect()
}

/// How to start agent `id`, as `agents.toml` says now: its program found on the login shell's
/// `PATH`, its arguments, its environment (its secrets read from the keychain; that `PATH`, unless
/// it sets its own); and that configuration, which the session keeps.
async fn command(shared: &Shared, id: &str) -> Result<(AgentCommand, Launch)> {
    let secrets = shared.secret_revision(id);
    let agent = shared
        .agents()
        .agent(id)
        .cloned()
        .ok_or_else(|| Error::UnknownAgent(id.to_owned()))?;
    let programs = shared.programs.current();
    let program = programs.find(&agent.command).ok_or_else(|| {
        Error::Agent(AgentFailure::NotInstalled {
            command: agent.command.clone(),
        })
    })?;
    let mut env = Vec::new();
    for (name, value) in &agent.env {
        let value = match value {
            EnvValue::Plain(value) => value.clone(),
            EnvValue::Keychain(account) => shared.tokens.get(account).await?.ok_or_else(|| {
                Error::Config(format!(
                    "agent {id:?}: the value of {name} is kept in the system keychain, and is not there: \
                     set it again in Settings › Agents"
                ))
            })?,
        };
        env.push((name.clone(), value));
    }
    // Found on the login shell's `PATH`, started with it: an adapter's `#!/usr/bin/env node`
    // finds its interpreter as in a terminal. The agent's own `PATH` wins.
    if !agent.env.contains_key("PATH") && !programs.path().is_empty() {
        env.push(("PATH".to_owned(), programs.path().to_string_lossy().into_owned()));
    }
    let command = AgentCommand {
        program,
        args: agent.args.clone(),
        env,
    };
    Ok((
        command,
        Launch {
            config: Arc::new(agent),
            secrets,
        },
    ))
}

/// How many events about a session are held until the agent's session is known.
const HELD: usize = 256;

/// How many events about sub-agents whose session is being stored are held, all told: the time a
/// write takes.
const HELD_CHILDREN: usize = 4096;

/// What an agent streams, published: about its own session once known, about the sub-agents it
/// announced, and about none; its requests routed back to it. The rest is refused: an agent speaks
/// for its own session, and for the sessions it announced, only.
///
/// Events about a session before its own is known are held, then the ones about it given in
/// order: the agent may speak about its new session before `session/new` has returned here. Once
/// known, they are published under the stored session's key, and written to its transcript in
/// the same order.
///
/// **Sub-agents.** The first `subagent_update` naming a child on the agent's session, or on a
/// child of it (nesting), announces it: the session it arrives on is its parent, for good. It is
/// refused (logged) when it names the session it arrives on, the agent's own, or a child of
/// another parent (here, or stored: another session's id is never taken over); later ones from
/// its parent patch it. The child's session is stored under its parent's ([`Queue::subagent`]);
/// its events are held meanwhile, then published under its key, in order; one
/// announced while too many are held is refused, nothing kept of it. An event about a
/// session that is neither the agent's nor announced is refused: ACP has the agent announce a
/// child before anything about it. It is not held for an announcement that may never come: held,
/// it would be published out of order with what the parent says of the child, and a runaway agent
/// could fill the memory with them. A request refused that way is answered "cancelled" at once,
/// unseen ([`Connection::dismiss`]), so that the agent does not wait for it. An announcement is
/// published as it arrives: one the store then refuses (another session's id) leaves no session,
/// and what follows about that child is refused.
struct Publish {
    events: broadcast::Sender<SessionEvent>,
    routes: Arc<Mutex<Routes>>,
    transcripts: Queue,
    this: Agent,
    /// Itself, for the callbacks of the sub-agents being stored.
    me: Weak<Publish>,
    /// How many events about sub-agents being stored are held at most ([`HELD_CHILDREN`]; fewer
    /// in tests).
    held_cap: usize,
    own: Mutex<Own>,
}

#[derive(Default)]
struct Own {
    /// The agent's session, and the stored one.
    session: Option<(SessionId, SessionKey)>,
    held: Vec<Event>,
    /// The sub-agents it announced, and those refused.
    children: HashMap<SessionId, Child>,
    /// Events held for children being stored, all told.
    held_children: usize,
    /// What it tells of its session followed for background snapshots, when the session works in
    /// a worktree.
    watcher: Option<crate::git::Watcher>,
    /// What it tells of its session followed for its follow-ups.
    follower: Option<work::Follower>,
}

/// A sub-agent, as its agent announced it.
struct Child {
    /// The session that announced it: never changes.
    parent: SessionId,
    stored: Stored,
}

/// Where a sub-agent's session stands.
enum Stored {
    /// Announced by a sub-agent still being stored itself: stored once its parent is. Its events,
    /// held until then.
    Announced(Vec<Event>),
    /// Being stored: its events, held until then.
    Pending(Vec<Event>),
    /// Stored, as this.
    Yes(SessionKey),
    /// The store refused it (another session's id), or its parent: what is said about it is
    /// refused.
    Refused,
}

impl Own {
    /// Why `speaker` may not announce `child`, if it may not: it names itself, the agent's
    /// session, another's child, or one refused.
    fn refuses(&self, speaker: &SessionId, child: &SessionId) -> Option<&'static str> {
        if child == speaker || self.session.as_ref().is_some_and(|(root, _)| root == child) {
            return Some("names itself or the agent's session");
        }
        match self.children.get(child) {
            Some(known) if &known.parent != speaker => Some("names another session's sub-agent"),
            Some(Child {
                stored: Stored::Refused,
                ..
            }) => Some("names a sub-agent refused"),
            // As many as its connection follows (refused ones count here): a runaway agent does
            // not fill the database.
            None if self.children.len() >= MAX_SUBAGENTS => Some("is one too many"),
            Some(_) | None => None,
        }
    }

    /// Holds `event` about `session`, a sub-agent not stored yet; gives it back when `cap` are.
    fn hold(&mut self, session: &SessionId, event: Event, cap: usize) -> Option<Event> {
        if self.held_children >= cap {
            return Some(event);
        }
        match self.children.get_mut(session).map(|child| &mut child.stored) {
            Some(Stored::Announced(held) | Stored::Pending(held)) => {
                held.push(event);
                self.held_children += 1;
                None
            }
            _ => Some(event),
        }
    }
}

impl Publish {
    fn new(shared: &Shared) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            events: shared.agent_events.clone(),
            routes: Arc::clone(&shared.sessions.requests),
            transcripts: shared.transcripts.clone(),
            this: Agent::default(),
            me: Weak::clone(me),
            held_cap: HELD_CHILDREN,
            own: Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Own> {
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn event(&self, event: Event) {
        let mut own = self.lock();
        self.route(&mut own, event);
    }

    /// `event`, published where its session says, `own` locked: in order with what was held.
    fn route(&self, own: &mut Own, event: Event) {
        let Some(session) = event.session.clone() else {
            return self.publish(None, event.update);
        };
        let Some((root, key)) = &own.session else {
            // Beyond, a runaway agent: refused.
            if own.held.len() < HELD {
                own.held.push(event);
            } else {
                self.refused(&event, "too many before its session is known");
            }
            return;
        };
        if &session == root {
            let key = *key;
            return self.speak(own, &session, key, event.update);
        }
        match own.children.get(&session).map(|child| &child.stored) {
            Some(Stored::Yes(key)) => {
                let key = *key;
                self.speak(own, &session, key, event.update);
            }
            Some(Stored::Announced(_) | Stored::Pending(_)) => {
                // A child it announces meanwhile is known at once: its own events, which may
                // come before this one is stored, are held for it in turn.
                if let Update::Subagent(announced) = &event.update {
                    // Not held (too many are): refused whole, nothing registered for the child.
                    let why = if own.held_children >= self.held_cap {
                        Some("comes while too many events are held")
                    } else {
                        own.refuses(&session, &announced.child)
                    };
                    if let Some(why) = why {
                        tracing::warn!(speaker = %session, child = %announced.child, "a sub-agent announcement refused: it {why}");
                        return;
                    }
                    own.children.entry(announced.child.clone()).or_insert_with(|| Child {
                        parent: session.clone(),
                        stored: Stored::Announced(Vec::new()),
                    });
                }
                if let Some(event) = own.hold(&session, event, self.held_cap) {
                    self.refused(&event, "too many while its sub-agent is stored");
                }
            }
            Some(Stored::Refused) => self.refused(&event, "a sub-agent refused"),
            None => self.refused(&event, "a session it did not announce"),
        }
    }

    /// What session `speaker` (stored as `key`) tells: published, an announcement checked first.
    /// The child's list an accepted announcement mirrors is then the child's own
    /// ([`Update::Background`]), right after it; refused, the announcement writes nothing, its
    /// list included.
    fn speak(&self, own: &mut Own, speaker: &SessionId, key: SessionKey, mut update: Update) {
        // What the agent's own session tells, published, is followed: for background snapshots,
        // and for its follow-ups.
        let is_own = own.session.as_ref().is_some_and(|(root, _)| root == speaker);
        let watcher = own.watcher.as_ref().filter(|_| is_own);
        let follower = own.follower.as_ref().filter(|_| is_own);
        if let Update::Subagent(announced) = &update
            && let Some(why) = own.refuses(speaker, &announced.child)
        {
            let child = &announced.child;
            tracing::warn!(%speaker, %child, "a sub-agent announcement refused: it {why}");
            return;
        }
        if let Some(watcher) = watcher {
            watcher.observed(&update);
        }
        if let Some(follower) = follower {
            follower.observed(&update);
        }
        let Update::Subagent(announced) = &mut update else {
            return self.publish(Some(key), update);
        };
        let child = announced.child.clone();
        let mirrored = announced.background.take().map(|listed| Event {
            session: Some(child.clone()),
            update: Update::Background(Some(listed)),
        });
        let update = Arc::new(update);
        // Its first announcement (or the first since its parent was stored): its session is
        // stored, what is said of it held until then.
        let held = match own.children.get_mut(&child).map(|known| &mut known.stored) {
            None => Some(Vec::new()),
            Some(stored @ Stored::Announced(_)) => match std::mem::replace(stored, Stored::Pending(Vec::new())) {
                Stored::Announced(held) => Some(held),
                _ => unreachable!("announced"),
            },
            Some(_) => None,
        };
        match held {
            Some(held) => {
                own.children.insert(
                    child.clone(),
                    Child {
                        parent: speaker.clone(),
                        stored: Stored::Pending(held),
                    },
                );
                let me = Weak::clone(&self.me);
                self.transcripts.subagent(
                    key,
                    Arc::clone(&update),
                    Box::new(move |stored| {
                        if let Some(publish) = me.upgrade() {
                            publish.child_stored(&child, stored);
                        }
                    }),
                );
            }
            None => self.transcripts.update(key, Arc::clone(&update)),
        }
        self.send(Some(key), update);
        if let Some(mirrored) = mirrored {
            self.route(own, mirrored);
        }
    }

    /// Sub-agent `child`'s session is stored as `key` (`None`: refused): what was held about it
    /// is published, in order; refused with it, and so are its descendants announced meanwhile.
    fn child_stored(&self, child: &SessionId, key: Option<SessionKey>) {
        let mut own = self.lock();
        let Some(known) = own.children.get_mut(child) else {
            return;
        };
        let held = match std::mem::replace(&mut known.stored, key.map_or(Stored::Refused, Stored::Yes)) {
            Stored::Pending(held) => held,
            stored => {
                known.stored = stored;
                return;
            }
        };
        own.held_children -= held.len();
        if key.is_none() {
            tracing::warn!(%child, "a sub-agent refused: its id is another session's");
            self.refuse_descendants(&mut own, child);
        }
        for event in held {
            self.route(&mut own, event);
        }
    }

    /// `parent` is refused: so are the children it announced that are not stored yet, and what is
    /// held about them.
    fn refuse_descendants(&self, own: &mut Own, parent: &SessionId) {
        let announced: Vec<SessionId> = own
            .children
            .iter()
            .filter(|(_, known)| &known.parent == parent && matches!(known.stored, Stored::Announced(_)))
            .map(|(id, _)| id.clone())
            .collect();
        for child in announced {
            if let Some(known) = own.children.get_mut(&child)
                && let Stored::Announced(held) = std::mem::replace(&mut known.stored, Stored::Refused)
            {
                own.held_children -= held.len();
                for event in held {
                    self.refused(&event, "a sub-agent refused");
                }
                self.refuse_descendants(own, &child);
            }
        }
    }

    /// The agent's session is `session`, stored as `key`: what was held about it is published,
    /// the rest refused. What it tells of it is followed by `watcher` and `follower`, when given.
    fn own(
        &self,
        session: &SessionId,
        key: SessionKey,
        watcher: Option<crate::git::Watcher>,
        follower: Option<work::Follower>,
    ) {
        let mut own = self.lock();
        if own.session.is_some() {
            return;
        }
        own.session = Some((session.clone(), key));
        own.watcher = watcher;
        own.follower = follower;
        for event in std::mem::take(&mut own.held) {
            self.route(&mut own, event);
        }
    }

    /// `event` is not published (`why`); a request in it is answered "cancelled", unseen, so the
    /// agent does not wait for it. Answered from a task: the agent's requests are not re-entered
    /// while they tell this.
    fn refused(&self, event: &Event, why: &str) {
        let id = match &event.update {
            Update::PermissionRequested(request) => request.id,
            Update::QuestionAsked(question) => question.id,
            _ => {
                tracing::debug!(session = ?event.session, "an agent event refused: {why}");
                return;
            }
        };
        tracing::warn!(session = ?event.session, "an agent request refused: {why}");
        let connection = self.this.get().and_then(Weak::upgrade);
        if let (Some(connection), Ok(runtime)) = (connection, tokio::runtime::Handle::try_current()) {
            runtime.spawn(async move { connection.dismiss(id) });
        }
    }

    fn publish(&self, session: Option<SessionKey>, update: Update) {
        // Shared, never copied: by the transcript's writer and every listener.
        let update = Arc::new(update);
        if let Some(session) = session {
            self.transcripts.update(session, Arc::clone(&update));
        }
        self.send(session, update);
    }

    /// Routes a request `update` asks back to its agent, and gives `update` to every listener.
    fn send(&self, session: Option<SessionKey>, update: Arc<Update>) {
        let mut routes = self.routes.lock().unwrap_or_else(PoisonError::into_inner);
        let route = || Arc::clone(&self.this);
        match &*update {
            Update::PermissionRequested(request) => {
                routes.insert(request.id, route());
            }
            Update::QuestionAsked(question) => {
                routes.insert(question.id, route());
            }
            Update::RequestClosed { id, .. } => {
                routes.remove(id);
            }
            _ => {}
        }
        drop(routes);
        if self.events.receiver_count() > 0 {
            let _ = self.events.send(SessionEvent { session, update });
        }
    }
}

/// Starts `command` in `folder`, what it streams published ([`Publish`]): its session is told
/// to the [`Publish`] once known.
async fn spawn(shared: &Shared, command: &AgentCommand, folder: &Path) -> Result<(Arc<Connection>, Arc<Publish>)> {
    let publish = Publish::new(shared);
    let connection = Connection::spawn(command, folder, {
        let publish = Arc::clone(&publish);
        move |event: Event| publish.event(event)
    })
    .await?;
    let connection = Arc::new(connection);
    let _ = publish.this.set(Arc::downgrade(&connection));
    Ok((connection, publish))
}

/// Agent `id`, started for a question about itself: in the temporary directory, no session. What
/// it asks meanwhile (signing in, say) is published.
async fn started(shared: &Shared, id: &str) -> Result<Arc<Connection>> {
    let (command, _) = command(shared, id).await?;
    let (connection, _) = spawn(shared, &command, &std::env::temp_dir()).await?;
    Ok(connection)
}

/// Stops `connection`, then gives `result`.
async fn stopped<T>(connection: Arc<Connection>, result: gargouille_agent::Result<T>) -> Result<T> {
    end(connection).await;
    Ok(result?)
}

/// Stops `connection`; a failure is only logged.
async fn end(connection: Arc<Connection>) {
    if let Err(error) = connection.stop().await {
        tracing::warn!("{error}");
    }
}

/// What agent `id` says about itself, and how it reaches its model: its provider set, as on every
/// start, a failure to set it told rather than failing the check.
pub(crate) async fn check(shared: &Shared, id: &str) -> Result<CheckedAgent> {
    let connection = started(shared, id).await?;
    let report = connection.report().clone();
    let access = route::access(shared, id, &connection).await;
    end(connection).await;
    Ok(CheckedAgent {
        report,
        access: access?,
    })
}

pub(crate) async fn sign_in(shared: &Shared, id: &str, method: &str) -> Result<()> {
    let connection = started(shared, id).await?;
    let signed_in = connection.sign_in(method).await;
    stopped(connection, signed_in).await
}

pub(crate) async fn sign_out(shared: &Shared, id: &str) -> Result<()> {
    let connection = started(shared, id).await?;
    let signed_out = connection.sign_out().await;
    stopped(connection, signed_out).await
}

/// `path`, absolute (from the engine's working directory).
fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|error| Error::Config(format!("{}: {error}", path.display())))
}

pub(crate) async fn start(
    shared: Arc<Shared>,
    agent: String,
    workplace: Workplace,
    options: StartOptions,
    starting: bool,
) -> Result<SessionKey> {
    start_about(shared, agent, workplace, options, None, starting).await
}

/// [`start`], the session about `context` (what its items give: [`context::session_context`]),
/// in its system prompt.
async fn start_about(
    shared: Arc<Shared>,
    agent: String,
    workplace: Workplace,
    options: StartOptions,
    context: Option<String>,
    starting: bool,
) -> Result<SessionKey> {
    let launch = command(&shared, &agent).await?;
    let options = (options, context);
    match workplace {
        Workplace::Folder(folder) => open(shared, launch, absolute(&folder)?, options, None, (false, starting)).await,
        Workplace::NewFolderIn(root) => {
            // A folder of its own, made for it: removed when it does not start.
            let own = new_folder(&absolute(&root)?).await?;
            let started = open(shared, launch, own.clone(), options, None, (true, starting)).await;
            if started.is_err()
                && let Err(error) = tokio::fs::remove_dir(&own).await
            {
                tracing::warn!(
                    "cannot remove {}, made for a session that did not start: {error}",
                    own.display()
                );
            }
            started
        }
        Workplace::Worktree { clone, request } => {
            // The session runs in a worktree of the clone, removed if it does not start.
            let worktree = crate::git::prepare(&shared, &absolute(&clone)?, &request).await?;
            let started = open(
                Arc::clone(&shared),
                launch,
                worktree.path.clone(),
                options,
                Some(worktree.clone()),
                (false, starting),
            )
            .await;
            match started {
                Ok(key) => crate::git::session_started(&shared, key, &worktree).await,
                Err(_) => crate::git::discard(&shared, &worktree).await,
            }
            started
        }
    }
}

/// Deletes the sessions left starting, never kept by their starter (the app quit while they
/// started): each with its folder or worktree, as a start that failed.
pub(crate) async fn delete_left_starting(shared: Arc<Shared>) {
    let left = match written(&shared, |w| w.left_starting()).await {
        Ok(left) => left,
        Err(error) => {
            tracing::warn!("cannot read the sessions left starting: {error}");
            return;
        }
    };
    for key in left {
        if let Err(error) = delete(Arc::clone(&shared), key).await {
            tracing::warn!(%key, "cannot remove a session left starting: {error}");
        }
    }
}

/// Starts `draft` with `message`, its first, answering on `answer`: the attachments' files
/// checked, what its items give read ([`context::session_context`]: for its system prompt), the
/// session started where it works ([`start`]), the message made (its text, the items' links, its
/// attachments) and accepted, then the turn going on by itself. When
/// any of it fails, nothing is left half-made: the session goes with its agent, the folder or
/// worktree made for it, its row; the message is given back ([`Error::Unsent`]). Nobody waiting
/// any more, it stops at its next step and leaves nothing; its answer dropped unkept, the session
/// goes ([`crate::Started`]).
pub(crate) async fn start_with_message(
    shared: Arc<Shared>,
    draft: SessionDraft,
    message: FirstMessage,
    answer: crate::handle::Answer<crate::Started>,
) {
    let unsent = |error, message| Error::Unsent(Box::new(crate::Unsent { error, message }));
    // What needs no agent first: nothing starts for a file that is not there.
    if let Err(error) = attachments::checked(message.attachments.clone()).await {
        answer.send(Err(unsent(error, message)));
        return;
    }
    if answer.given_up() {
        return;
    }
    // What its items give, before its agent starts: it goes in the session's system prompt.
    let context = if message.items.is_empty() {
        None
    } else {
        context::session_context(&shared, message.items.clone()).await
    };
    if answer.given_up() {
        return;
    }
    let (about, links) = context.map_or((None, Vec::new()), |context| (Some(context.text), context.links));
    let started = start_about(
        Arc::clone(&shared),
        draft.agent,
        draft.workplace,
        draft.options,
        about,
        true,
    )
    .await;
    let key = match started {
        Ok(key) => key,
        Err(error) => return answer.send(Err(unsent(error, message))),
    };
    let removed = |why: &'static str| {
        let shared = Arc::clone(&shared);
        async move {
            if let Err(error) = delete(shared, key).await {
                tracing::warn!(%key, "cannot remove a session {why}: {error}");
            }
        }
    };
    if answer.given_up() {
        return removed("nobody waits for any more").await;
    }
    match first_turn(&shared, key, &message, links).await {
        Ok(turn) => answer.send(Ok(crate::Started {
            key,
            turn: crate::Handle::spawn(&tokio::runtime::Handle::current(), turn),
            claim: crate::Claim::new(&shared, key),
        })),
        Err(error) => {
            removed("whose first message did not go").await;
            answer.send(Err(unsent(error, message)));
        }
    }
}

/// Session `key`'s first message, `message`, accepted, its items given as `links` (what they say
/// is in the session's system prompt): its turn.
async fn first_turn(
    shared: &Arc<Shared>,
    key: SessionKey,
    message: &FirstMessage,
    links: Vec<PromptContent>,
) -> Result<futures::future::BoxFuture<'static, Result<StopReason>>> {
    // Review comments, cited in the session's folder, lead what it reads; the items' links go
    // between the text and the attachments as the message's chips.
    let prompt = match &message.review {
        Some(review) => {
            let mut prompt = review::review_prompt(
                shared,
                key,
                review.item.clone(),
                review.comments.clone(),
                review.files.clone(),
            )
            .await?;
            prompt.extend(
                attachments::prompt(shared, key, message.text.clone(), links, message.attachments.clone()).await?,
            );
            prompt
        }
        None => attachments::prompt(shared, key, message.text.clone(), links, message.attachments.clone()).await?,
    };
    accepted(shared, key, prompt).await
}

/// A new empty folder under `root` (made too when missing), named for now
/// (`2026-12-12T10-31-04Z`; `-2`, `-3`… after it when that one exists): never one already there.
async fn new_folder(root: &Path) -> Result<PathBuf> {
    let cannot = |path: &Path, error: std::io::Error| Error::Config(format!("{}: {error}", path.display()));
    tokio::fs::create_dir_all(root)
        .await
        .map_err(|error| cannot(root, error))?;
    // `:` is no file name's on Windows.
    let name = Timestamp::now().to_rfc3339().replace(':', "-");
    for n in 1_u32.. {
        let folder = if n == 1 {
            root.join(&name)
        } else {
            root.join(format!("{name}-{n}"))
        };
        match tokio::fs::create_dir(&folder).await {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(cannot(&folder, error)),
        }
    }
    unreachable!("a free name comes before u32::MAX")
}

/// Starts `command` in `folder` and opens a session with it there, stored with `options` and
/// `worktree`, where it works in git, about `context` (its items, in its system prompt);
/// `own_folder` when Gargouille made `folder` for it; `starting` when its first message starts
/// it: not listed until its starter keeps it.
async fn open(
    shared: Arc<Shared>,
    (command, launch): (AgentCommand, Launch),
    folder: PathBuf,
    (options, context): (StartOptions, Option<String>),
    worktree: Option<gargouille_model::agent::Worktree>,
    (own_folder, starting): (bool, bool),
) -> Result<SessionKey> {
    let directories = options
        .additional_directories
        .iter()
        .map(|directory| absolute(directory))
        .collect::<Result<Vec<_>>>()?;
    // The session's own, else its agent's (`agents.toml`).
    let own = options
        .system_prompt
        .filter(|prompt| !prompt.trim().is_empty())
        .or_else(|| launch.config.system_prompt.clone());
    let agent = launch.config.id.clone();
    let (connection, publish) = spawn(&shared, &command, &folder).await?;
    // Its provider, before any session: none set, no session.
    if let Err(error) = route::apply(&shared, &launch.config, &connection).await {
        end(connection).await;
        return Err(error);
    }
    // Gargouille's instructions, its own and what it is about: sent with the session when the
    // agent takes it; before the first prompt's text otherwise, when there is more than
    // Gargouille's to say.
    let acp = connection.report().sessions.system_prompt;
    let system_prompt = instructions::system_prompt(acp, own.as_deref(), context.as_deref());
    let sent = (system_prompt.is_some() && acp).then_some(SystemPromptSent::Acp);
    let setup = SessionSetup {
        additional_directories: directories.clone(),
        system_prompt: sent.and(system_prompt.clone()),
    };
    // Signed out, say: the agent is ended, the failure told.
    let session = match connection.open_session(&folder, &setup).await {
        Ok(session) => session,
        Err(error) => return stopped(connection, Err(error)).await,
    };
    // The agent gone meanwhile: ended, the failure told.
    if let Err(error) = remembered(&shared, &agent, &connection, &session).await {
        return stopped(connection, Err(error)).await;
    }
    let (stored_agent, stored_session) = (agent.clone(), session.clone());
    let in_worktree = worktree.is_some();
    let now = Timestamp::now();
    let key = written(&shared, move |w| {
        let key = w.create_session(&NewSession {
            agent: &stored_agent,
            agent_session: &stored_session,
            folder: &folder,
            additional_directories: &directories,
            about: options.about.as_ref(),
            agent_title: None,
            system_prompt: system_prompt.as_deref(),
            system_prompt_sent: sent,
            status: SessionStatus::Open,
            created_at: now,
            updated_at: now,
            starting,
        })?;
        if let Some(worktree) = &worktree {
            w.set_session_worktree(key, worktree)?;
        }
        w.link_from_start(key, &options.links, now)?;
        if own_folder {
            w.set_session_owns_folder(key)?;
        }
        Ok(key)
    })
    .await;
    let key = match key {
        Ok(key) => key,
        Err(error) => {
            end(connection).await;
            return Err(error);
        }
    };
    let work = work::Work::new(&shared, key);
    publish.own(
        &session,
        key,
        in_worktree.then(|| crate::git::Watcher::new(&shared, key)),
        Some(work::Follower::new(Arc::clone(&work))),
    );
    register(&shared, key, connection, (agent, session), launch, work);
    Ok(key)
}

/// Session `key` runs with `connection`. When the agent ends by itself (it crashed, say), the
/// session is detached.
fn register(
    shared: &Arc<Shared>,
    key: SessionKey,
    connection: Arc<Connection>,
    (agent, agent_session): (String, SessionId),
    launch: Launch,
    work: Arc<work::Work>,
) {
    let generation = shared.sessions.generation.fetch_add(1, Ordering::Relaxed);
    let ended = connection.ended();
    let replaced = shared.sessions.lock().insert(
        key,
        Running {
            connection,
            agent,
            agent_session,
            generation,
            launch,
            work,
        },
    );
    if let Some(replaced) = replaced {
        // Two resumes at once: the first agent is not needed (dropping it ends it).
        tracing::debug!(%key, "the session was attached twice");
        drop(replaced);
    }
    // What the agents' lists count (sessions on old settings) changed.
    let told = Arc::clone(shared);
    tokio::spawn(async move { told.agents_changed().await });
    let shared = Arc::downgrade(shared);
    tokio::spawn(async move {
        ended.await;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let gone = {
            let mut running = shared.sessions.lock();
            let ours = running
                .get(&key)
                .is_some_and(|running| running.generation == generation);
            ours.then(|| running.remove(&key))
        };
        if gone.is_some() {
            shared.agents_changed().await;
            shared.transcripts.flush().await;
            let now = Timestamp::now();
            if let Err(error) = written(&shared, move |w| {
                w.set_session_status(key, SessionStatus::Detached, now)?;
                w.forget_subagent_activity(key)
            })
            .await
            {
                tracing::warn!(%key, "cannot detach the session: {error}");
            }
        }
    });
}

/// Sets on `session`, new, the config options the user chose for `agent` and it still offers
/// with that value, where they differ: in the agent's order, the options read again after each
/// one, since one may change the others (a model, its efforts). A choice not offered is kept for
/// later sessions. A choice refused is logged; only the agent stopping or crashing fails the
/// session.
async fn remembered(
    shared: &Shared,
    agent: &str,
    connection: &Connection,
    session: &SessionId,
) -> gargouille_agent::Result<()> {
    let id = agent.to_owned();
    let choices = match shared.store(move |store| store.read(|r| r.agent_choices(&id))).await {
        Ok(choices) => choices.into_iter().collect::<HashMap<_, _>>(),
        Err(error) => {
            tracing::warn!(agent, "cannot read the agent's remembered choices: {error}");
            return Ok(());
        }
    };
    // Each option is set once at most: an agent changing it back cannot loop.
    let mut tried = HashSet::new();
    while let Some((id, value)) = next_choice(&connection.config_options(session), &choices, &tried) {
        tried.insert(id.clone());
        match connection.set_config_option(session, &id, value).await {
            Ok(_) => {}
            Err(
                error @ (gargouille_agent::Error::Stopped
                | gargouille_agent::Error::Failure(AgentFailure::Crashed { .. })),
            ) => {
                return Err(error);
            }
            Err(error) => tracing::warn!(agent, %session, option = id, "cannot set a remembered choice: {error}"),
        }
    }
    Ok(())
}

/// The first of `options` with a choice it allows and does not have, not `tried` yet.
fn next_choice(
    options: &[ConfigOption],
    choices: &HashMap<String, ConfigValue>,
    tried: &HashSet<String>,
) -> Option<(String, ConfigValue)> {
    options.iter().find_map(|option| {
        let value = choices.get(&option.id)?;
        (!tried.contains(&option.id) && option.check(value).is_ok() && option.current() != *value)
            .then(|| (option.id.clone(), value.clone()))
    })
}

/// A session's system prompt before the text of its first prompt, for an agent that takes no
/// system prompt: set apart, so that it reads as instructions rather than the user's words. A
/// prompt not starting with text starts with a block of its own, the instructions alone.
fn with_system_prompt(system_prompt: &str, prompt: &[PromptContent]) -> Vec<PromptContent> {
    before_text(&format!("Instructions for this session:\n\n{system_prompt}"), prompt)
}

/// `said` before the text of `prompt`, set apart from it; a block of its own before a prompt not
/// starting with text.
fn before_text(said: &str, prompt: &[PromptContent]) -> Vec<PromptContent> {
    match prompt {
        [PromptContent::Text(text), rest @ ..] => {
            std::iter::once(PromptContent::Text(format!("{said}\n\n---\n\n{text}")))
                .chain(rest.iter().cloned())
                .collect()
        }
        _ => std::iter::once(PromptContent::Text(said.to_owned()))
            .chain(prompt.iter().cloned())
            .collect(),
    }
}

/// What session `key`'s agent takes in a prompt beyond text and resource links: the app tells the
/// user before sending what it does not take ([`PromptSupport::check`]).
pub(crate) async fn prompt_support(shared: &Shared, key: SessionKey) -> Result<PromptSupport> {
    Ok(running(shared, key).await?.connection.report().prompt)
}

/// Sends `prompt` to session `key`'s agent; resolves when the turn ends. Checked first, whole,
/// against what the agent takes ([`PromptSupport::accepts`]): a prompt refused is not stored and
/// is not sent ([`Error::Prompt`]). The prompt is shared by the transcript and the agent: no
/// payload is copied. What the user did on items and the agent was not told goes before its text
/// ([`events::note`]): read and the user's words queued at once, while no event is queued
/// ([`events::Telling`]), so that each event is either in this note and before the user's words,
/// or after them and in a later one. The session's system prompt, for an agent that takes none,
/// goes before both until it reached the agent. Both count as delivered once the agent took the
/// prompt ([`delivered`]): a prompt that failed, or that it refused, leaves them to the next one.
/// Two prompts at once in a session (the app sends one at a time) may both carry them: told twice
/// rather than never.
pub(crate) async fn prompt(shared: &Arc<Shared>, key: SessionKey, prompt: Vec<PromptContent>) -> Result<StopReason> {
    accepted(shared, key, prompt).await?.await
}

/// [`prompt`] up to the agent being asked: checked, and the user's message queued for the
/// transcript; the turn, which resolves when it ends.
pub(crate) async fn accepted(
    shared: &Arc<Shared>,
    key: SessionKey,
    prompt: Vec<PromptContent>,
) -> Result<futures::future::BoxFuture<'static, Result<StopReason>>> {
    let running = running(shared, key).await?;
    let support = running.connection.report().prompt;
    support.accepts(&prompt)?;
    // What the agent did on its own until now ends there; from now on, it is this turn's.
    let prompted = running.work.prompted().await;
    // Once the previous turn's end is done in git (its snapshot, its links, which read the
    // user's last message: this one is queued after), or the follow-up's.
    let turn = crate::git::turn_starts(shared, key).await;
    let telling = shared.telling.hold().await;
    // The events queued so far, written: read with what goes before the prompt.
    shared.transcripts.flush().await;
    // The system prompt, when it goes before this prompt's text (still to send: one query),
    // checked with it.
    let (pending, events) = shared
        .store(move |store| store.read(|r| Ok((r.pending_system_prompt(key)?, r.item_events_to_tell(key)?))))
        .await?;
    let noted = events::note(shared, &events).map(|note| before_text(&note, &prompt));
    let base = noted.as_deref().unwrap_or(&prompt);
    let with = pending.map(|system_prompt| with_system_prompt(&system_prompt, base));
    support.accepts(with.as_deref().unwrap_or(base))?;
    let instructed = with.is_some();
    let sent = with.or(noted);
    let prompt: Arc<[PromptContent]> = prompt.into();
    // Before the turn's updates and the events told from now on: in order in the transcript.
    shared.transcripts.user_message(key, Arc::clone(&prompt));
    drop(telling);
    let shared = Arc::clone(shared);
    Ok(Box::pin(async move {
        let stop = running
            .connection
            .prompt(&running.agent_session, sent.as_deref().unwrap_or(&prompt))
            .await;
        // What the agent does from now on is a follow-up, with its own end.
        drop(prompted);
        // First, before the agent goes on by itself: what it told of this turn, written, and read.
        shared.transcripts.flush().await;
        let worked = crate::git::worked(&shared, key).await;
        if let Ok(stop) = &stop {
            delivered(&shared, key, *stop, instructed, events.last().map(|event| event.seq)).await;
        }
        // The turn ended (the agent idle, or gone): what it worked on offered for
        // linking, its worktree snapshotted, in the background.
        crate::git::turn_ended(&shared, key, turn, worked).await;
        // Whatever it ended with, the session's own item, the items linked to it and those its
        // agent named read again, in the background: what its agent did to them shows.
        crate::items::work_ended(&shared, key).await;
        Ok(stop?)
    }))
}

/// Session `key`'s turn ended with `stop`, its prompt carrying the session's system prompt
/// (`instructed`) and the item events up to entry `through`: they reached the agent, unless it
/// refused the prompt. ACP v1 says a refused prompt and what follows are left out of the next
/// prompt's context; v2 does not say, and is treated the same: told again rather than lost. Any
/// other end (`EndTurn`, `MaxTokens`, `MaxTurnRequests`, `Cancelled`, v2's `Other`) means the
/// agent had the prompt; an error ends the turn as `Err`, never here, but for one that comes after
/// a cancel, which the connection ends as `Cancelled`: counted delivered, the agent having been
/// asked to stop. Not marked when the store fails: sent again with the next prompt rather than
/// never.
async fn delivered(shared: &Shared, key: SessionKey, stop: StopReason, instructed: bool, through: Option<i64>) {
    if stop == StopReason::Refusal || (!instructed && through.is_none()) {
        return;
    }
    let marked = written(shared, move |w| {
        if instructed {
            w.mark_system_prompt_sent(key)?;
        }
        match through {
            Some(through) => w.mark_item_events_told(key, through),
            None => Ok(()),
        }
    })
    .await;
    if let Err(error) = marked {
        tracing::warn!(session = %key, "what the prompt told the agent is not marked delivered: {error}");
    }
}

/// Sets config option `id` of `session`, then remembers it for its agent's next sessions.
pub(crate) async fn set_config_option(
    shared: &Shared,
    session: SessionKey,
    id: String,
    value: ConfigValue,
) -> Result<Vec<ConfigOption>> {
    let Running {
        connection,
        agent,
        agent_session,
        ..
    } = running(shared, session).await?;
    let options = connection.set_config_option(&agent_session, &id, value.clone()).await?;
    shared
        .store(move |store| store.write(|w| w.set_agent_choice(&agent, &id, &value, Timestamp::now())))
        .await?;
    shared.transcripts.flush().await;
    Ok(options)
}

/// Cancels sub-agent `child`'s work through its tree's agent, when it allows it (the agent's
/// connection checks: nothing is sent otherwise).
pub(crate) async fn cancel_subagent(shared: &Shared, child: SessionKey) -> Result<()> {
    let summary = summary(shared, child).await?;
    if summary.parent.is_none() {
        return Err(Error::Agent(AgentFailure::Unsupported {
            what: format!("cancelling {child} as a sub-agent: it is not one"),
        }));
    }
    let root = shared
        .store(move |store| store.read(|r| r.session_root(child)))
        .await?
        .ok_or(Error::UnknownSession(child))?;
    let running = shared.sessions.running(root).ok_or(Error::NotRunning(root))?;
    Ok(running.connection.cancel_subagent(&summary.agent_session)?)
}

/// The connection that drives `key`, and the agent's id for it: its own agent, or for a
/// sub-agent's session its tree's ([`Error::NotRunning`] when that does not run).
async fn driving(shared: &Shared, key: SessionKey) -> Result<(Arc<Connection>, SessionId)> {
    if let Some(running) = shared.sessions.running(key) {
        return Ok((running.connection, running.agent_session));
    }
    let summary = summary(shared, key).await?;
    if summary.parent.is_none() {
        return Err(Error::NotRunning(key));
    }
    let root = shared
        .store(move |store| store.read(|r| r.session_root(key)))
        .await?
        .ok_or(Error::UnknownSession(key))?;
    let running = shared.sessions.running(root).ok_or(Error::NotRunning(root))?;
    Ok((running.connection, summary.agent_session))
}

/// Cancels tool call `id` of session `key` (a sub-agent's too) on its own, through the agent
/// driving it, which checks the tool call allows it now (ACP v2 only; nothing is sent
/// otherwise). The agent's final status, stored as it comes, confirms.
pub(crate) async fn cancel_tool_call(shared: &Shared, key: SessionKey, id: String) -> Result<()> {
    let (connection, session) = driving(shared, key).await?;
    Ok(connection.cancel_tool_call(&session, &id).await?)
}

/// Stops the process of terminal `id` of session `key` (a sub-agent's too), as
/// [`cancel_tool_call`]: its exit status confirms.
pub(crate) async fn cancel_terminal(shared: &Shared, key: SessionKey, id: String) -> Result<()> {
    let (connection, session) = driving(shared, key).await?;
    Ok(connection.cancel_terminal(&session, &id).await?)
}

pub(crate) async fn cancel(shared: &Shared, session: SessionKey) -> Result<()> {
    let running = running(shared, session).await?;
    Ok(running.connection.cancel(&running.agent_session)?)
}

/// Reattaches stored session `key` to a new process of its agent (`session/resume`), with the
/// same directories and system prompt when the agent takes them. An agent that does not resume
/// sessions, or no longer knows this one, leaves it as history: detached, and
/// [`Error::NotResumable`]. Already running: nothing to do.
pub(crate) async fn resume(shared: Arc<Shared>, key: SessionKey) -> Result<()> {
    if shared.sessions.running(key).is_some() {
        return Ok(());
    }
    let summary = top_level(&shared, key).await?;
    // Replayed as stored when the session started (including any item context read then, not
    // re-read on resume).
    let system_prompt = shared.store(move |store| store.read(|r| r.system_prompt(key))).await?;
    let (command, launch) = command(&shared, &summary.agent).await?;
    let in_worktree = crate::git::worktree_of(&shared, key).await.is_some();
    let (connection, publish) = spawn(&shared, &command, &summary.folder).await?;
    let work = work::Work::new(&shared, key);
    publish.own(
        &summary.agent_session,
        key,
        in_worktree.then(|| crate::git::Watcher::new(&shared, key)),
        Some(work::Follower::new(Arc::clone(&work))),
    );
    let supports = connection.report().sessions;
    if !supports.resume {
        end(connection).await;
        return not_resumable(
            &shared,
            key,
            AgentFailure::Unsupported {
                what: "resuming sessions".into(),
            },
        )
        .await;
    }
    // Its provider, set again on this process: none set, not resumed.
    if let Err(error) = route::apply(&shared, &launch.config, &connection).await {
        end(connection).await;
        return Err(error);
    }
    if !summary.additional_directories.is_empty() && !supports.additional_directories {
        tracing::warn!(%key, "the agent no longer takes additional directories: resumed without them");
    }
    // What its sub-agents were doing and allowed is not current: what the agent tells from now on
    // is (`session/resume` replays nothing).
    written(&shared, move |w| w.forget_subagent_activity(key)).await?;
    let setup = SessionSetup {
        additional_directories: if supports.additional_directories {
            summary.additional_directories.clone()
        } else {
            Vec::new()
        },
        // The same as when it was opened: never one it did not get then.
        system_prompt: system_prompt
            .filter(|_| summary.system_prompt_sent == Some(SystemPromptSent::Acp) && supports.system_prompt),
    };
    match connection
        .resume_session(&summary.agent_session, &summary.folder, &setup)
        .await
    {
        Ok(()) => {}
        Err(gargouille_agent::Error::Failure(failure @ AgentFailure::UnknownSession { .. })) => {
            end(connection).await;
            return not_resumable(&shared, key, failure).await;
        }
        Err(error) => {
            end(connection).await;
            forget_told(&shared, key).await;
            return Err(error.into());
        }
    }
    // What it told before answering (its sub-agents announced again, say) is stored once this
    // resolves, as after a prompt.
    shared.transcripts.flush().await;
    let now = Timestamp::now();
    let status = written(&shared, move |w| w.set_session_status(key, SessionStatus::Open, now)).await;
    if let Err(error) = status {
        end(connection).await;
        return Err(error);
    }
    register(
        &shared,
        key,
        connection,
        (summary.agent, summary.agent_session),
        launch,
        work,
    );
    Ok(())
}

/// Session `key` cannot be reattached: detached, and told why. What its agent told of its
/// sub-agents meanwhile is not current.
async fn not_resumable(shared: &Shared, key: SessionKey, why: AgentFailure) -> Result<()> {
    shared.transcripts.flush().await;
    let now = Timestamp::now();
    written(shared, move |w| {
        w.set_session_status(key, SessionStatus::Detached, now)?;
        w.forget_subagent_activity(key)
    })
    .await?;
    Err(Error::NotResumable { session: key, why })
}

/// A resume of `key` failed: what its agent told of its sub-agents during it is not current, once
/// written.
async fn forget_told(shared: &Shared, key: SessionKey) {
    shared.transcripts.flush().await;
    if let Err(error) = written(shared, move |w| w.forget_subagent_activity(key)).await {
        tracing::warn!(%key, "cannot forget what its sub-agents were doing: {error}");
    }
}

/// Closes session `key`: `session/close` when its agent can (`-32002` counts as closed), then the
/// agent stopped. The session stays stored, closed.
pub(crate) async fn close(shared: &Shared, key: SessionKey) -> Result<()> {
    // A sub-agent's is refused before anything is taken.
    if shared.sessions.running(key).is_none() {
        top_level(shared, key).await?;
    }
    let running = shared.sessions.take(key);
    if let Some(running) = running {
        shared.agents_changed().await;
        if running.connection.report().sessions.close
            && let Err(error) = running.connection.close_session(&running.agent_session).await
        {
            tracing::warn!(%key, "the agent did not close the session: {error}");
        }
        end(running.connection).await;
    }
    shared.transcripts.flush().await;
    let now = Timestamp::now();
    // Its sub-agents with it: their work no longer known (the agent cancels it).
    let closed = written(shared, move |w| {
        let closed = w.set_session_status(key, SessionStatus::Closed, now)?;
        w.forget_subagent_activity(key)?;
        Ok(closed)
    })
    .await?;
    if !closed {
        return Err(Error::UnknownSession(key));
    }
    Ok(())
}

/// Deletes session `key` and its transcript; its agent stops first when it runs. The agent is
/// asked to delete it too (`session/delete`) when it can: started for that when it does not run.
/// What became of it there is told; the local delete happens in any case.
pub(crate) async fn delete(shared: Arc<Shared>, key: SessionKey) -> Result<AgentDeletion> {
    let summary = top_level(&shared, key).await?;
    let at_agent = match shared.sessions.take(key) {
        Some(running) => {
            shared.agents_changed().await;
            if running.connection.report().sessions.close
                && let Err(error) = running.connection.close_session(&running.agent_session).await
            {
                tracing::debug!(%key, "the agent did not close the session: {error}");
            }
            let deleted = deleted_at(&running.connection, &running.agent_session).await;
            end(running.connection).await;
            deleted
        }
        None => match started(&shared, &summary.agent).await {
            Ok(connection) => {
                let deleted = deleted_at(&connection, &summary.agent_session).await;
                end(connection).await;
                deleted
            }
            Err(error) => AgentDeletion::Failed(failure(error)),
        },
    };
    shared.transcripts.flush().await;
    let own_folder = shared
        .store(move |store| store.read(|r| r.session_owns_folder(key)))
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%key, "cannot tell whether the session's folder is its own, it stays: {error}");
            false
        });
    let worktree = crate::git::worktree_of(&shared, key).await;
    // Its worktree with it, when Gargouille created it (never the clone): removed before the
    // session is, so that once it is gone, so is its worktree.
    crate::git::session_deleted(&shared, key, worktree).await;
    written(&shared, move |w| w.delete_session(key)).await?;
    // The folder made for it goes with it while empty: what the agent wrote there stays.
    if own_folder && let Err(error) = tokio::fs::remove_dir(&summary.folder).await {
        tracing::debug!(%key, "the session's folder stays: {error}");
    }
    Ok(at_agent)
}

/// `session` deleted at the agent of `connection`, when it can.
async fn deleted_at(connection: &Connection, session: &SessionId) -> AgentDeletion {
    if !connection.report().sessions.delete {
        return AgentDeletion::Unsupported;
    }
    match connection.delete_session(session).await {
        Ok(()) => AgentDeletion::Deleted,
        Err(error) => AgentDeletion::Failed(failure(error.into())),
    }
}

/// `error`, as the user is told an agent's failure.
fn failure(error: Error) -> AgentFailure {
    match error {
        Error::Agent(failure) => failure,
        error => AgentFailure::Other {
            code: None,
            message: error.to_string(),
        },
    }
}

/// Agent `agent`'s sessions (`session/list`), in `folder` only when given, each with its stored
/// session when Gargouille has it.
pub(crate) async fn list_sessions(
    shared: &Shared,
    agent: String,
    folder: Option<PathBuf>,
) -> Result<Vec<AgentSession>> {
    let folder = folder.as_deref().map(absolute).transpose()?;
    let connection = started(shared, &agent).await?;
    let listed = connection.list_sessions(folder.as_deref()).await;
    let mut sessions = stopped(connection, listed).await?;
    let ids: Vec<SessionId> = sessions.iter().map(|session| session.id.clone()).collect();
    let stored = shared
        .store(move |store| {
            store.read(|r| {
                ids.iter()
                    .map(|id| r.session_by_agent(&agent, id))
                    .collect::<gargouille_store::Result<Vec<_>>>()
            })
        })
        .await?;
    for (session, stored) in sessions.iter_mut().zip(stored) {
        session.stored = stored;
    }
    Ok(sessions)
}

/// Stores `session`, listed by agent `agent`, as a detached session with an empty transcript: it
/// can be resumed. Already stored: its key.
pub(crate) async fn import(shared: &Shared, agent: String, session: AgentSession) -> Result<SessionKey> {
    shared
        .agents()
        .agent(&agent)
        .ok_or_else(|| Error::UnknownAgent(agent.clone()))?;
    let folder = absolute(&session.folder)?;
    let now = Timestamp::now();
    written(shared, move |w| {
        if let Some(key) = w.session_by_agent(&agent, &session.id)? {
            return Ok(key);
        }
        w.create_session(&NewSession {
            agent: &agent,
            agent_session: &session.id,
            folder: &folder,
            additional_directories: &session.additional_directories,
            about: None,
            agent_title: session.title.as_deref(),
            system_prompt: None,
            system_prompt_sent: None,
            status: SessionStatus::Detached,
            created_at: now,
            updated_at: session.updated_at.unwrap_or(now),
            starting: false,
        })
    })
    .await
}

/// Answers permission request `id`: its connection tells the answer as an event, written to the
/// transcript as everything it tells is, in order.
pub(crate) fn answer_permission(shared: &Shared, id: RequestId, answer: PermissionAnswer) -> Result<()> {
    Ok(shared.sessions.asking(id)?.answer_permission(id, answer)?)
}

/// Answers question `id`, as [`answer_permission`].
pub(crate) fn answer_question(shared: &Shared, id: RequestId, answer: QuestionAnswer) -> Result<()> {
    Ok(shared.sessions.asking(id)?.answer_question(id, answer)?)
}

/// How many agent events the channel keeps for a listener that is behind: past them it lags
/// ([`RecvError::Lagged`](tokio::sync::broadcast::error::RecvError::Lagged)), and reads the
/// transcript again from the store. While anyone listens, the channel keeps the last ones however
/// far listeners are: an event's update is shared ([`SessionEvent::update`]), not copied, but a
/// large tool call stays in memory until this many events came after it. Bounded so, a busy agent
/// pins a few hundred updates at most.
const EVENTS: usize = 256;

/// The channel agent events are published on.
pub(crate) fn channel() -> broadcast::Sender<SessionEvent> {
    broadcast::channel(EVENTS).0
}

#[cfg(test)]
mod tests {
    use gargouille_model::agent::{ToolCall, ToolContent};
    use gargouille_store::Store;

    use super::*;
    use crate::tests::TempDir;

    fn texts(prompt: &[PromptContent]) -> Vec<Option<&str>> {
        prompt
            .iter()
            .map(|block| match block {
                PromptContent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The system prompt goes before the first text, set apart; before a prompt not starting
    /// with text, it is a block of its own, the instructions alone.
    #[test]
    fn the_system_prompt_is_set_apart_from_the_users_words() {
        let image = PromptContent::Image {
            data: b"png".as_slice().into(),
            mime_type: "image/png".into(),
            uri: None,
        };
        let text = PromptContent::Text("what is it?".into());

        assert_eq!(
            texts(&with_system_prompt("Be brief.", &[text.clone(), image.clone()])),
            [
                Some("Instructions for this session:\n\nBe brief.\n\n---\n\nwhat is it?"),
                None
            ]
        );
        assert_eq!(
            texts(&with_system_prompt("Be brief.", &[image, text])),
            [
                Some("Instructions for this session:\n\nBe brief."),
                None,
                Some("what is it?")
            ]
        );
    }

    /// What an agent tells is shared by the event every listener receives and the transcript's
    /// writer: one update, never copied.
    #[test]
    fn a_published_update_is_shared_with_the_transcript_not_copied() {
        let dir = TempDir::new();
        let store = Arc::new(Store::open(&dir.0.join("gargouille.db")).unwrap());
        let (transcripts, _writer) = Queue::new(store, broadcast::channel(16).0);
        let events = channel();
        let (mut first, mut second) = (events.subscribe(), events.subscribe());
        let publish = Publish {
            events,
            routes: Arc::default(),
            transcripts: transcripts.clone(),
            this: Agent::default(),
            me: Weak::new(),
            held_cap: HELD_CHILDREN,
            own: Mutex::default(),
        };

        publish.publish(
            Some(SessionKey(1)),
            Update::ToolCall(ToolCall {
                id: "call-1".into(),
                content: Some(vec![ToolContent::Text("x".repeat(1_000_000))]),
                ..ToolCall::default()
            }),
        );

        let (first, second) = (first.try_recv().unwrap(), second.try_recv().unwrap());
        let queued = transcripts.queued_updates();
        assert!(Arc::ptr_eq(&first.update, &second.update));
        assert!(Arc::ptr_eq(&first.update, &queued[0]));
    }

    /// A [`Publish`] whose agent's session is `root`, stored as session 1, its events on
    /// `received`; the writer is not run: sub-agents are told stored by hand.
    fn publishing(root: &str) -> (Arc<Publish>, broadcast::Receiver<SessionEvent>, Queue, TempDir) {
        publishing_holding(root, HELD_CHILDREN)
    }

    /// [`publishing`], holding `held_cap` events about sub-agents being stored at most.
    fn publishing_holding(
        root: &str,
        held_cap: usize,
    ) -> (Arc<Publish>, broadcast::Receiver<SessionEvent>, Queue, TempDir) {
        let dir = TempDir::new();
        let store = Arc::new(Store::open(&dir.0.join("gargouille.db")).unwrap());
        let (transcripts, _writer) = Queue::new(store, broadcast::channel(16).0);
        let events = channel();
        let received = events.subscribe();
        let publish = Arc::new_cyclic(|me| Publish {
            events,
            routes: Arc::default(),
            transcripts: transcripts.clone(),
            this: Agent::default(),
            me: Weak::clone(me),
            held_cap,
            own: Mutex::default(),
        });
        publish.own(&SessionId(root.into()), SessionKey(1), None, None);
        (publish, received, transcripts, dir)
    }

    fn on(session: &str, update: Update) -> Event {
        Event {
            session: Some(SessionId(session.into())),
            update,
        }
    }

    fn says(text: &str) -> Update {
        Update::Message(gargouille_model::agent::MessageChunk {
            role: gargouille_model::agent::MessageRole::Agent,
            id: None,
            text: text.into(),
            replaces: false,
        })
    }

    fn announces(child: &str) -> Update {
        Update::Subagent(gargouille_model::agent::SubagentUpdate {
            child: SessionId(child.into()),
            title: gargouille_model::agent::Patch::Unchanged,
            description: gargouille_model::agent::Patch::Unchanged,
            cwd: gargouille_model::agent::Patch::Unchanged,
            additional_directories: gargouille_model::agent::Patch::Unchanged,
            capabilities: gargouille_model::agent::Patch::Unchanged,
            state: gargouille_model::agent::Patch::Unchanged,
            background: None,
        })
    }

    /// [`announces`], mirroring `child`'s background list `listed`.
    fn mirrors(child: &str, listed: &[&str]) -> Update {
        let mut update = announces(child);
        if let Update::Subagent(announced) = &mut update {
            announced.background = Some(
                listed
                    .iter()
                    .map(|id| gargouille_model::agent::BackgroundWork::Terminal((*id).into()))
                    .collect(),
            );
        }
        update
    }

    fn published(received: &mut broadcast::Receiver<SessionEvent>) -> Vec<(Option<SessionKey>, Update)> {
        std::iter::from_fn(|| received.try_recv().ok())
            .map(|event| (event.session, Arc::unwrap_or_clone(event.update)))
            .collect()
    }

    /// A child's events wait for its session to be stored, in order; so do those of a child it
    /// announces meanwhile, which may come before it is stored too.
    #[test]
    fn a_sub_agents_events_wait_for_its_session_then_come_in_order() {
        let (publish, mut received, _transcripts, _dir) = publishing("s");
        let key = |key| Some(SessionKey(key));

        publish.event(on("s", announces("c")));
        publish.event(on("c", says("one")));
        publish.event(on("c", announces("g")));
        publish.event(on("g", says("deep")));
        publish.event(on("c", says("two")));
        publish.event(on("s", says("meanwhile")));
        // Only the parent's, so far.
        assert_eq!(
            published(&mut received),
            [(key(1), announces("c")), (key(1), says("meanwhile"))]
        );

        publish.child_stored(&SessionId("c".into()), Some(SessionKey(2)));
        assert_eq!(
            published(&mut received),
            [(key(2), says("one")), (key(2), announces("g")), (key(2), says("two"))]
        );
        publish.child_stored(&SessionId("g".into()), Some(SessionKey(3)));
        assert_eq!(published(&mut received), [(key(3), says("deep"))]);
        publish.event(on("g", says("deeper")));
        assert_eq!(published(&mut received), [(key(3), says("deeper"))]);
    }

    /// A child the store refuses takes its held events, and the children it announced meanwhile,
    /// with it; nothing is said for a session never announced.
    #[test]
    fn a_sub_agent_refused_takes_what_it_held_and_its_children_with_it() {
        let (publish, mut received, _transcripts, _dir) = publishing("s");

        publish.event(on("ghost", says("boo")));
        publish.event(on("s", announces("s")));
        publish.event(on("s", announces("c")));
        publish.event(on("c", says("held")));
        publish.event(on("c", announces("g")));
        publish.event(on("g", says("deep")));
        publish.child_stored(&SessionId("c".into()), None);
        publish.event(on("c", says("after")));
        publish.event(on("g", says("after")));
        publish.event(on("s", announces("c")));

        assert_eq!(published(&mut received), [(Some(SessionKey(1)), announces("c"))]);
        let own = publish.lock();
        assert_eq!(own.held_children, 0);
        assert!(matches!(own.children[&SessionId("g".into())].stored, Stored::Refused));
    }

    /// A child's list mirrored in its announcement is the child's, published once the
    /// announcement is accepted, after it; a refused announcement (naming the agent's session, or
    /// another's child) writes no list.
    #[test]
    fn a_mirrored_list_belongs_to_the_child_only_when_its_announcement_is_accepted() {
        let (publish, mut received, _transcripts, _dir) = publishing("s");
        let key = |key| Some(SessionKey(key));
        let terminals = |ids: &[&str]| {
            Update::Background(Some(
                ids.iter()
                    .map(|id| gargouille_model::agent::BackgroundWork::Terminal((*id).into()))
                    .collect(),
            ))
        };

        publish.event(on("s", mirrors("c", &["ct"])));
        publish.event(on("s", mirrors("d", &["dt"])));
        publish.child_stored(&SessionId("c".into()), Some(SessionKey(2)));
        publish.child_stored(&SessionId("d".into()), Some(SessionKey(3)));
        assert_eq!(
            published(&mut received),
            [
                (key(1), announces("c")),
                (key(1), announces("d")),
                (key(2), terminals(&["ct"])),
                (key(3), terminals(&["dt"])),
            ]
        );

        publish.event(on("c", mirrors("s", &[])));
        publish.event(on("c", mirrors("d", &[])));
        assert_eq!(published(&mut received), []);
        // Accepted again, once stored: right after the announcement.
        publish.event(on("s", mirrors("c", &[])));
        assert_eq!(
            published(&mut received),
            [(key(1), announces("c")), (key(2), terminals(&[]))]
        );
    }

    /// A child announced while its parent is stored, once as many events as can be are held, is
    /// refused: nothing is registered for it, and a request it sends later is refused (answered
    /// "cancelled") like any session never announced, never held.
    #[test]
    fn an_announcement_over_the_held_cap_registers_nothing() {
        let (publish, mut received, _transcripts, _dir) = publishing_holding("s", 2);
        let request = Update::PermissionRequested(gargouille_model::agent::PermissionRequest {
            id: RequestId(7),
            session: SessionId("g".into()),
            tool_call: Some(ToolCall::default()),
            options: Vec::new(),
            title: None,
            description: None,
            command: None,
        });

        publish.event(on("s", announces("c")));
        publish.event(on("c", says("one")));
        publish.event(on("c", says("two")));
        publish.event(on("c", announces("g")));
        assert!(!publish.lock().children.contains_key(&SessionId("g".into())));
        publish.child_stored(&SessionId("c".into()), Some(SessionKey(2)));
        publish.event(on("g", request));

        assert_eq!(
            published(&mut received),
            [
                (Some(SessionKey(1)), announces("c")),
                (Some(SessionKey(2)), says("one")),
                (Some(SessionKey(2)), says("two")),
            ]
        );
        let own = publish.lock();
        assert!(!own.children.contains_key(&SessionId("g".into())));
        assert_eq!(own.held_children, 0);
    }
}
