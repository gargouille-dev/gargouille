//! What Gargouille knows of the coding agents: `agents.toml` (with Gargouille's own), whether each
//! one's program is found, what each said about itself when it was started, and the secrets the
//! user asked to see. The pages and dialogs read it and ask it for changes.
//!
//! It knows no window: what goes wrong is what a change returns, for its caller to say.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::LocalBoxFuture;
use gargouille_engine::{AgentConfig, AgentsConfig, AgentsFile, Engine, EnvValue, secret_account};
use gargouille_model::agent::CheckedAgent;
use gargouille_platform::Programs;
use gpui_kit::{App, AsyncApp, Context, Entity, SharedString, Subscription, Task};

use super::Bridge;
use crate::setup::{Vault, off_the_ui};
use crate::text;

/// What an agent said about itself, asked to the running engine: which starts it, then stops it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentCheck {
    /// Being asked.
    Checking,
    /// What it said, and how it reaches its model.
    Said(Box<CheckedAgent>),
    /// It did not start, or did not say: why.
    Failed(SharedString),
}

/// Why an agent's variables, or the secrets kept for them, are not what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unwritten {
    /// The keychain refused the secret: nothing was written.
    Keychain(SharedString),
    /// `agents.toml` could not be saved: it and the keychain are as they were.
    File(SharedString),
    /// `agents.toml` was written, but the keychain still holds a secret nothing names any more.
    Left(SharedString),
}

/// What a change of an agent's variables ends with. It is made whether this is waited for or not.
pub(crate) type Writing = LocalBoxFuture<'static, Result<(), Unwritten>>;

/// The coding agents, shared by every settings page.
pub struct AgentsStore {
    /// `agents.toml`.
    file: PathBuf,
    /// The system keychain, where the agents' secrets are.
    vault: Arc<dyn Vault>,
    /// The login shell's `PATH`, where the agents' programs are looked up.
    programs: Programs,
    /// The running engine's bridge, when it started.
    bridge: Option<Entity<Bridge>>,
    /// What `agents.toml` says, with Gargouille's own agents, or why it cannot be read.
    agents: Result<AgentsConfig, SharedString>,
    /// Where each agent's program was found, on the login shell's `PATH`.
    found: HashMap<String, PathBuf>,
    /// Waiting for the login shell's `PATH`, as the app starts.
    _resolving: Task<()>,
    /// Asking the login shell for its `PATH` again.
    refreshing: Option<Task<()>>,
    /// What each agent said about itself, asked to the running engine.
    checks: HashMap<String, AgentCheck>,
    /// The checks in flight, by agent; a new one replaces (cancels) the last.
    checking: HashMap<String, Task<()>>,
    /// The last of the agents' variables to write, or of their secrets to read: it waits for the
    /// one before ([`Self::in_turn`]).
    last_turn: Option<Task<()>>,
    /// The secrets the user asked to see, being read, by keychain account.
    reading: HashSet<String>,
    /// The secrets the user asked to see, by keychain account: read then, dropped once hidden, or
    /// once written again.
    shown_secrets: HashMap<String, SharedString>,
    /// Following the sessions of the running engine: how many run with old settings.
    sessions_changes: Option<Subscription>,
}

impl std::fmt::Debug for AgentsStore {
    /// Never the secrets shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentsStore")
            .field("file", &self.file)
            .field("checks", &self.checks)
            .finish_non_exhaustive()
    }
}

impl AgentsStore {
    /// The agents of the `agents.toml` at `file`, their secrets in `vault`, their programs looked
    /// up in `programs`: now, and once the login shell's `PATH` is resolved.
    pub(crate) fn new(file: PathBuf, vault: Arc<dyn Vault>, programs: Programs, cx: &mut Context<Self>) -> Self {
        let mut store = Self {
            file,
            vault,
            bridge: None,
            agents: Err(SharedString::default()),
            found: HashMap::new(),
            _resolving: Self::follow_programs(&programs, cx),
            programs,
            refreshing: None,
            checks: HashMap::new(),
            checking: HashMap::new(),
            last_turn: None,
            reading: HashSet::new(),
            shown_secrets: HashMap::new(),
            sessions_changes: None,
        };
        store.read_file();
        store
    }

    // What is known.

    /// The agents, Gargouille's own and `agents.toml`'s; none when it cannot be read.
    pub(crate) fn all(&self) -> &[AgentConfig] {
        self.agents.as_ref().map_or(&[][..], |agents| agents.agents.as_slice())
    }

    /// The agent `id`, if there is one.
    pub(crate) fn get(&self, id: &str) -> Option<&AgentConfig> {
        self.all().iter().find(|agent| agent.id == id)
    }

    /// Why `agents.toml` cannot be read, if it cannot.
    pub(crate) fn unreadable(&self) -> Option<&SharedString> {
        self.agents.as_ref().err()
    }

    /// Whether `id` is the agent a session starts with when none is chosen.
    pub(crate) fn is_default(&self, id: &str) -> bool {
        self.agents
            .as_ref()
            .is_ok_and(|agents| agents.default.as_deref() == Some(id))
    }

    /// Whether agent `id`'s program was found, the last time it was looked up.
    pub(crate) fn installed(&self, id: &str) -> bool {
        self.found.contains_key(id)
    }

    /// Where agent `id`'s program was found on the login shell's `PATH`, the last time it was
    /// looked up.
    pub(crate) fn found_at(&self, id: &str) -> Option<&Path> {
        self.found.get(id).map(PathBuf::as_path)
    }

    /// What agent `id` said about itself, once asked.
    pub(crate) fn check_of(&self, id: &str) -> Option<&AgentCheck> {
        self.checks.get(id)
    }

    /// How many sessions of agent `id` run with old settings: the engine's agents, as its
    /// bridge reads them (again on each change of `agents.toml`, and as sessions start
    /// and end).
    pub(crate) fn outdated(&self, id: &str, cx: &App) -> usize {
        let Some(bridge) = &self.bridge else { return 0 };
        let list = bridge.read(cx).sessions().read(cx);
        list.agents()
            .iter()
            .find(|agent| agent.id == id)
            .map_or(0, |agent| agent.outdated_sessions)
    }

    /// The value of agent `id`'s secret `name`, while the user asked to see it.
    pub(crate) fn shown_secret(&self, id: &str, name: &str) -> Option<SharedString> {
        self.shown_secrets.get(&secret_account(id, name)).cloned()
    }

    // Reading the file and looking the programs up.

    /// The engine started (`bridge` is on it), or stopped. It reads `agents.toml` as it starts: so
    /// does the store. What the agents said to the last one goes.
    pub(crate) fn set_engine(&mut self, bridge: Option<Entity<Bridge>>, cx: &mut Context<Self>) {
        self.sessions_changes = bridge.as_ref().map(|bridge| {
            let sessions = bridge.read(cx).sessions().clone();
            cx.observe(&sessions, |_, _, cx| cx.notify())
        });
        self.bridge = bridge;
        self.checks.clear();
        self.checking.clear();
        self.reload(cx);
    }

    /// The running engine, when it started.
    fn engine(&self, cx: &App) -> Option<Arc<Engine>> {
        self.bridge.as_ref().map(|bridge| Arc::clone(bridge.read(cx).engine()))
    }

    /// Reads `agents.toml` again, and looks each agent's program up on the login shell's `PATH`
    /// as resolved (never waiting for it).
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_file();
        cx.notify();
    }

    /// [`Self::reload`], telling nobody.
    fn read_file(&mut self) {
        self.agents = AgentsConfig::load(&self.file).map_err(|error| error.to_string().into());
        let programs = self.programs.current();
        self.found = self
            .all()
            .iter()
            .filter_map(|agent| programs.find(&agent.command).map(|found| (agent.id.clone(), found)))
            .collect();
    }

    /// Once the login shell's `PATH` is resolved (it is, off the UI thread, as the app starts),
    /// the agents' programs are looked up on it, and those found since are asked what they are.
    fn follow_programs(programs: &Programs, cx: &Context<Self>) -> Task<()> {
        let programs = programs.clone();
        let resolved = cx.background_executor().spawn(async move { programs.wait_resolved() });
        cx.spawn(async move |store, cx| {
            resolved.await;
            let _ = store.update(cx, |store, cx| {
                for id in store.read_again(cx) {
                    store.check(&id, cx);
                }
            });
        })
    }

    /// [`Self::reload`], forgetting what the agents said that no longer holds. What one said is of
    /// how it started, and of its program found: those to ask again, their programs found, are the
    /// ones added, started otherwise now, or found since.
    fn read_again(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let (before, found) = (self.all().to_vec(), self.found.clone());
        self.reload(cx);
        let ask: Vec<String> = self
            .all()
            .iter()
            .filter(|agent| self.installed(&agent.id))
            .filter(|agent| {
                !found.contains_key(&agent.id) || !before.iter().any(|old| old.id == agent.id && old.starts_like(agent))
            })
            .map(|agent| agent.id.clone())
            .collect();
        let holds = |id: &String| self.found.contains_key(id) && !ask.contains(id);
        self.checks.retain(|id, _| holds(id));
        self.checking.retain(|id, _| holds(id));
        ask
    }

    /// The command row's "Check again": the login shell asked again (an install added a
    /// directory to it), `agents.toml` read again and given to the running engine, then agent
    /// `id` asked what it is.
    pub(crate) fn look_again(&mut self, id: &str, cx: &mut Context<Self>) {
        let programs = self.programs.clone();
        let refreshed = cx.background_executor().spawn(async move { programs.refresh() });
        let id = id.to_owned();
        self.refreshing = Some(cx.spawn(async move |store, cx| {
            refreshed.await;
            let _ = store.update(cx, |store, cx| {
                let asked = store.written(cx);
                // Its program just found: asked already.
                if !asked.contains(&id) {
                    store.check(&id, cx);
                }
            });
        }));
    }

    // Asking the agents what they are.

    /// Asks the running engine what agent `id` says about itself: the "Check again". Its program
    /// is looked up first; one not found is not started.
    pub(crate) fn check(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(agent) = self.get(id) else { return };
        let Some(found) = self.programs.find(&agent.command) else {
            self.found.remove(id);
            self.checks.remove(id);
            self.checking.remove(id);
            cx.notify();
            return;
        };
        self.found.insert(id.to_owned(), found);
        let Some(engine) = self.engine(cx) else {
            self.checks
                .insert(id.to_owned(), AgentCheck::Failed(text("settings.agent.no_engine")));
            cx.notify();
            return;
        };
        let call = engine.check_agent(id.to_owned());
        let key = id.to_owned();
        let task = cx.spawn(async move |store, cx| {
            let outcome = call.await;
            let _ = store.update(cx, |store, cx| {
                let check = match outcome {
                    Ok(checked) => AgentCheck::Said(Box::new(checked)),
                    Err(error) => AgentCheck::Failed(error.to_string().into()),
                };
                store.checking.remove(&key);
                store.checks.insert(key, check);
                cx.notify();
            });
        });
        self.checks.insert(id.to_owned(), AgentCheck::Checking);
        self.checking.insert(id.to_owned(), task);
        cx.notify();
    }

    /// Asks each installed agent (or `only` this one) what it says about itself, once per
    /// engine.
    pub(crate) fn check_once(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        if self.bridge.is_none() {
            return;
        }
        let unasked: Vec<String> = self
            .all()
            .iter()
            .map(|agent| agent.id.clone())
            .filter(|id| only.is_none_or(|only| only == id))
            .filter(|id| self.installed(id) && !self.checks.contains_key(id))
            .collect();
        for id in unasked {
            self.check(&id, cx);
        }
    }

    /// Provider `provider` changed: what the agents through it said is of the provider as it was,
    /// asked again.
    pub(crate) fn provider_changed(&mut self, provider: &str, cx: &mut Context<Self>) {
        let through: Vec<String> = self
            .through(provider)
            .map(|agent| agent.id.clone())
            .filter(|id| self.checks.contains_key(id))
            .collect();
        for id in through {
            self.check(&id, cx);
        }
    }

    /// The agents reaching their model through provider `provider`.
    pub(crate) fn through<'a>(&'a self, provider: &'a str) -> impl Iterator<Item = &'a AgentConfig> + 'a {
        self.all()
            .iter()
            .filter(move |agent| agent.provider.as_deref() == Some(provider))
    }

    // Writing `agents.toml`.

    /// Changes `agents.toml` with `change`, saves it and gives it to the running engine.
    ///
    /// # Errors
    ///
    /// Why it was not saved: nothing changed.
    pub(crate) fn change<T>(
        &mut self,
        change: impl FnOnce(&mut AgentsFile) -> gargouille_engine::Result<T>,
        cx: &mut Context<Self>,
    ) -> Result<T, SharedString> {
        let changed = AgentsFile::open(&self.file).and_then(|mut file| {
            let changed = change(&mut file)?;
            file.save()?;
            Ok(changed)
        });
        let changed = changed.map_err(|error| SharedString::from(error.to_string()))?;
        self.written(cx);
        Ok(changed)
    }

    /// `agents.toml` was written: read again, and given to the running engine, which keeps
    /// running: an agent's next session starts as the file now says, a running one keeps what it
    /// started with. The agents it changed are asked again: those returned.
    fn written(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let ask = self.read_again(cx);
        if let (Some(engine), Ok(config)) = (self.engine(cx), &self.agents) {
            // The engine has them from this call on: what is asked next is of them. Its answer
            // only says that it told the frontends.
            drop(engine.set_agents(config.clone()));
            for id in &ask {
                self.check(id, cx);
            }
            return ask;
        }
        Vec::new()
    }

    /// Makes agent `id` the one a session starts with when none is chosen.
    ///
    /// # Errors
    ///
    /// As [`Self::change`].
    pub(crate) fn make_default(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.change(|file| file.set_default(Some(id)), cx)
    }

    /// Agent `id` reaches its model through provider `provider` (of `providers.toml`), or its own
    /// sign-in (`None`): the engine sets the provider each time it starts the agent.
    ///
    /// # Errors
    ///
    /// As [`Self::change`].
    pub(crate) fn choose_provider(
        &mut self,
        id: &str,
        provider: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        if self.get(id).and_then(|agent| agent.provider.as_deref()) == provider {
            return Ok(());
        }
        self.change(|file| file.set_provider(id, provider), cx)
    }

    // What an agent's variables are, and its secrets: written in turn.

    /// Does `work` once what was asked before is done, to its end: whoever asked may go meanwhile
    /// (a dialog closed, its window), only the answer is lost. The keychain answers when it wants
    /// (the user may be asked to unlock it), so two changes of a variable that did not wait for
    /// each other could leave `agents.toml` naming a secret the keychain no longer has.
    fn in_turn(
        &mut self,
        work: impl AsyncFnOnce(Entity<Self>, &mut AsyncApp) -> Result<(), Unwritten> + 'static,
        cx: &mut Context<Self>,
    ) -> Writing {
        let before = self.last_turn.take();
        let (answer, answered) = futures::channel::oneshot::channel();
        // Held by its own turn until it ends, whoever else lets go of it.
        let store = cx.entity();
        self.last_turn = Some(cx.spawn(async move |_, cx| {
            if let Some(before) = before {
                before.await;
            }
            let _ = answer.send(work(store, cx).await);
        }));
        Box::pin(async move {
            // Never answered: Gargouille is closing.
            answered
                .await
                .unwrap_or_else(|error| Err(Unwritten::File(error.to_string().into())))
        })
    }

    /// Removes the secrets the keychain keeps under `accounts`, no longer named by `agents.toml`,
    /// and no longer shows them.
    async fn forget(store: &Entity<Self>, accounts: Vec<String>, cx: &mut AsyncApp) -> Result<(), Unwritten> {
        let vault = store.update(cx, |store, cx| {
            for account in &accounts {
                store.reading.remove(account);
                store.shown_secrets.remove(account);
            }
            cx.notify();
            Arc::clone(&store.vault)
        });
        let mut forgotten = Ok(());
        for account in accounts {
            // One left does not keep the others.
            if let Err(error) = off_the_ui(&vault, move |vault| vault.delete(account)).await {
                forgotten = Err(Unwritten::Left(error.into()));
            }
        }
        forgotten
    }

    /// Removes agent `id`, one the user added: no longer the default if it was. What it said and
    /// the secrets kept for it go once it is gone from the file.
    pub(crate) fn remove(&mut self, id: &str, cx: &mut Context<Self>) -> Writing {
        let id = id.to_owned();
        self.in_turn(
            async move |store, cx| {
                let kept = store.update(cx, |store, cx| {
                    let kept = store.get(&id).map_or_default(|agent| {
                        let secrets = agent
                            .env
                            .iter()
                            .filter(|(_, value)| matches!(value, EnvValue::Keychain(_)));
                        // Its own accounts only, never one the file names.
                        secrets.map(|(name, _)| secret_account(&id, name)).collect()
                    });
                    store.change(
                        |file| {
                            // The file's default, not the one read before: it may have changed
                            // since.
                            if file.config()?.default.as_deref() == Some(id.as_str()) {
                                file.set_default(None)?;
                            }
                            file.remove_agent(&id)
                        },
                        cx,
                    )?;
                    Ok(kept)
                });
                Self::forget(&store, kept.map_err(Unwritten::File)?, cx).await
            },
            cx,
        )
    }

    /// Writes agent `id`'s variable `name` to `agents.toml`: `value`, or none, which takes it off
    /// (a built-in one comes back as it is, one of the user's is gone). A secret the keychain kept
    /// for it goes from there next.
    pub(crate) fn set_variable(
        &mut self,
        id: &str,
        name: &str,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) -> Writing {
        let (id, name) = (id.to_owned(), name.to_owned());
        self.in_turn(
            async move |store, cx| {
                let kept = store.update(cx, |store, cx| {
                    let kept = matches!(
                        store.get(&id).and_then(|agent| agent.env.get(&name)),
                        Some(EnvValue::Keychain(_))
                    );
                    store.change(
                        |file| match value {
                            Some(value) => file.set_variable(&id, &name, &EnvValue::Plain(value)),
                            None => file.remove_variable(&id, &name),
                        },
                        cx,
                    )?;
                    // Its own account only, never one the file names.
                    Ok(kept.then(|| secret_account(&id, &name)))
                });
                let kept = kept.map_err(Unwritten::File)?;
                Self::forget(&store, kept.into_iter().collect(), cx).await
            },
            cx,
        )
    }

    /// Keeps `value` as agent `id`'s secret `name`: the keychain written first (what it held kept
    /// aside), then its reference to `agents.toml`; when the file cannot be saved, the keychain
    /// gets back what it held. The running engine is told, so that the sessions started before
    /// count as on old settings, and the agent asked again: it may be the key it lacked.
    pub(crate) fn keep_secret(
        &mut self,
        (id, name, value): (String, String, String),
        cx: &mut Context<Self>,
    ) -> Writing {
        let vault = Arc::clone(&self.vault);
        let account = secret_account(&id, &name);
        self.in_turn(
            async move |store, cx| {
                let refused = |error: String| Unwritten::Keychain(error.into());
                let (aside, written) = (account.clone(), account.clone());
                let held = off_the_ui(&vault, move |vault| vault.read(aside))
                    .await
                    .map_err(refused)?;
                off_the_ui(&vault, move |vault| vault.set(written, value))
                    .await
                    .map_err(refused)?;
                let saved = store.update(cx, |store, cx| store.name_secret(&id, &name, cx));
                let Err(why) = saved else { return Ok(()) };
                // The keychain as it was.
                let _ = match held {
                    Some(old) => off_the_ui(&vault, move |vault| vault.set(account, old)).await,
                    None => off_the_ui(&vault, move |vault| vault.delete(account)).await,
                };
                Err(Unwritten::File(why))
            },
            cx,
        )
    }

    /// Agent `id`'s secret `name` was written to the keychain: `agents.toml` names it, and the
    /// engine is told.
    fn name_secret(&mut self, id: &str, name: &str, cx: &mut Context<Self>) -> Result<(), SharedString> {
        let account = secret_account(id, name);
        let reference = EnvValue::Keychain(account.clone());
        let named = self.get(id).and_then(|agent| agent.env.get(name)) == Some(&reference);
        self.change(|file| file.set_variable(id, name, &reference), cx)?;
        self.reading.remove(&account);
        self.shown_secrets.remove(&account);
        if let Some(engine) = self.engine(cx) {
            // Only the count of sessions on old settings depends on it, which comes back with
            // the sessions.
            drop(engine.secret_written(id.to_owned()));
        }
        // Named before, the file says the same: the agent was not asked again for it.
        if named && self.installed(id) {
            self.check(id, cx);
        }
        Ok(())
    }

    /// Shows the value of agent `id`'s secret `name` (read from the keychain now, its own account
    /// only), or hides it (dropped).
    pub(crate) fn show_secret(&mut self, id: &str, name: &str, show: bool, cx: &mut Context<Self>) {
        let account = secret_account(id, name);
        if !show {
            self.reading.remove(&account);
            self.shown_secrets.remove(&account);
            cx.notify();
            return;
        }
        if !self.reading.insert(account.clone()) {
            return;
        }
        let vault = Arc::clone(&self.vault);
        drop(self.in_turn(
            async move |store, cx| {
                let asked = account.clone();
                let read = off_the_ui(&vault, move |vault| vault.read(asked)).await;
                store.update(cx, |store, cx| {
                    // Hidden meanwhile, not there, or unreadable: it stays hidden.
                    if store.reading.remove(&account)
                        && let Ok(Some(value)) = read
                    {
                        store.shown_secrets.insert(account, value.into());
                    }
                    cx.notify();
                });
                Ok(())
            },
            cx,
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use gargouille_engine::NewAgent;
    use gargouille_platform::ProgramPath;
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::super::fixture::{Memory, engine};
    use super::*;

    /// A store with no engine, its `agents.toml` in a folder of the test's own, removed with it.
    struct Fixture {
        folder: PathBuf,
        vault: Arc<Memory>,
        store: Entity<AgentsStore>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Fixture {
        /// `name`: the test's, no other's.
        fn new(name: &str, cx: &mut TestAppContext) -> Self {
            // The keychain answers from a thread of its own.
            cx.executor().allow_parking();
            let folder = std::env::temp_dir().join(format!("gargouille-agents-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let vault = Arc::new(Memory::default());
            let (file, keychain) = (folder.join("agents.toml"), Arc::clone(&vault));
            let programs = Programs::fixed(ProgramPath::new(OsString::new(), None));
            let store = cx.new(|cx| AgentsStore::new(file, keychain, programs, cx));
            store.update(cx, |store, cx| {
                store
                    .change(
                        |file| {
                            file.set_agent(&NewAgent {
                                id: "mine".into(),
                                name: "Mine".into(),
                                command: "mine-acp".into(),
                                args: Vec::new(),
                                env: Vec::new(),
                            })
                        },
                        cx,
                    )
                    .unwrap();
            });
            Self { folder, vault, store }
        }

        /// Makes `agents.toml` one that cannot be read, nor changed.
        fn break_file(&self) {
            std::fs::write(self.folder.join("agents.toml"), "not = [toml").unwrap();
        }

        /// Keeps `value` as the secret `KEY` of the agent.
        async fn keep(&self, value: &str, cx: &mut TestAppContext) -> Result<(), Unwritten> {
            let secret = ("mine".to_owned(), "KEY".to_owned(), value.to_owned());
            self.store.update(cx, |store, cx| store.keep_secret(secret, cx)).await
        }

        /// Runs an engine on the files of the test's folder, for the store.
        fn run_an_engine(&self, cx: &mut TestAppContext) {
            let bridge = cx.update(|cx| Bridge::new(engine(&self.folder, &self.vault), cx));
            self.store.update(cx, |store, cx| store.set_engine(Some(bridge), cx));
        }

        fn variable(&self, cx: &mut TestAppContext) -> Option<EnvValue> {
            self.store
                .read_with(cx, |store, _| store.get("mine")?.env.get("KEY").cloned())
        }
    }

    /// A program found on every platform, which given `--list` only lists its tests: this one.
    fn this_program() -> String {
        std::env::current_exe().unwrap().display().to_string()
    }

    fn account() -> String {
        secret_account("mine", "KEY")
    }

    #[gpui_kit::test]
    async fn removing_the_default_agent_leaves_no_default_nor_its_secrets(cx: &mut TestAppContext) {
        let agents = Fixture::new("default", cx);
        agents.keep("s3cret", cx).await.unwrap();
        let removed = agents.store.update(cx, |store, cx| {
            store.make_default("mine", cx).unwrap();
            assert!(store.is_default("mine"));
            store.remove("mine", cx)
        });
        assert_eq!(removed.await, Ok(()));
        agents.store.read_with(cx, |store, _| {
            assert!(store.get("mine").is_none());
            assert!(!store.is_default("mine"));
        });
        assert_eq!(agents.vault.holds(&account()), None, "an agent of that id finds none");
    }

    #[gpui_kit::test]
    fn a_change_that_cannot_be_saved_says_why_and_changes_nothing(cx: &mut TestAppContext) {
        let agents = Fixture::new("unsaved", cx);
        agents.break_file();
        agents.store.update(cx, |store, cx| {
            assert!(store.make_default("mine", cx).is_err());
            assert!(!store.is_default("mine"));
            assert!(store.get("mine").is_some(), "as last read");
        });
    }

    #[gpui_kit::test]
    fn an_agent_whose_program_is_not_found_is_not_started(cx: &mut TestAppContext) {
        let agents = Fixture::new("engine", cx);
        agents.store.update(cx, |store, cx| {
            store.check("mine", cx);
            assert_eq!(store.check_of("mine"), None, "its program is not found: not started");
            store.check_once(None, cx);
            assert_eq!(store.check_of("mine"), None);
        });
    }

    #[gpui_kit::test]
    async fn a_secret_is_in_the_keychain_and_only_named_in_the_file(cx: &mut TestAppContext) {
        let agents = Fixture::new("secret", cx);
        assert_eq!(agents.keep("s3cret", cx).await, Ok(()));
        assert_eq!(agents.vault.holds(&account()).as_deref(), Some("s3cret"));
        assert_eq!(agents.variable(cx), Some(EnvValue::Keychain(account())));
        let file = std::fs::read_to_string(agents.folder.join("agents.toml")).unwrap();
        assert!(!file.contains("s3cret"), "{file}");
    }

    #[gpui_kit::test]
    async fn a_secret_the_file_cannot_name_leaves_the_keychain_as_it_was(cx: &mut TestAppContext) {
        let agents = Fixture::new("restored", cx);
        agents.keep("old", cx).await.unwrap();
        agents.break_file();
        assert!(matches!(agents.keep("new", cx).await, Err(Unwritten::File(_))));
        assert_eq!(agents.vault.holds(&account()).as_deref(), Some("old"));
    }

    #[gpui_kit::test]
    async fn a_secret_made_plain_leaves_the_keychain_or_says_it_did_not(cx: &mut TestAppContext) {
        let agents = Fixture::new("forgotten", cx);
        for locked in [false, true] {
            agents.keep("s3cret", cx).await.unwrap();
            *agents.vault.locked.lock().unwrap() = locked;
            let forgetting = agents.store.update(cx, |store, cx| {
                store.set_variable("mine", "KEY", Some("plain".to_owned()), cx)
            });
            assert_eq!(matches!(forgetting.await, Err(Unwritten::Left(_))), locked);
            assert_eq!(agents.vault.holds(&account()).is_some(), locked);
            assert_eq!(agents.variable(cx), Some(EnvValue::Plain("plain".into())));
        }
    }

    #[gpui_kit::test]
    async fn a_secret_kept_while_the_one_before_is_forgotten_stays(cx: &mut TestAppContext) {
        let agents = Fixture::new("turns", cx);
        agents.keep("old", cx).await.unwrap();
        let (let_go, held) = std::sync::mpsc::channel();
        *agents.vault.held.lock().unwrap() = Some(held);
        let (taken_off, kept) = agents.store.update(cx, |store, cx| {
            let secret = ("mine".to_owned(), "KEY".to_owned(), "new".to_owned());
            (
                store.set_variable("mine", "KEY", None, cx),
                store.keep_secret(secret, cx),
            )
        });
        let_go.send(()).unwrap();
        assert_eq!((taken_off.await, kept.await), (Ok(()), Ok(())));
        assert_eq!(agents.vault.holds(&account()).as_deref(), Some("new"));
        assert_eq!(agents.variable(cx), Some(EnvValue::Keychain(account())));
    }

    #[gpui_kit::test]
    async fn a_secret_nobody_waits_for_is_written_to_its_end(cx: &mut TestAppContext) {
        let agents = Fixture::new("left", cx);
        agents.store.update(cx, |store, cx| {
            let secret = ("mine".to_owned(), "KEY".to_owned(), "s3cret".to_owned());
            drop(store.keep_secret(secret, cx));
        });
        // The next in turn: done once the one before is.
        let next = agents.store.update(cx, |store, cx| {
            store.set_variable("mine", "OTHER", Some("1".to_owned()), cx)
        });
        next.await.unwrap();
        assert_eq!(agents.vault.holds(&account()).as_deref(), Some("s3cret"));
        assert_eq!(agents.variable(cx), Some(EnvValue::Keychain(account())));
    }

    /// Two changes in a row: the second, which does not touch how the agent starts, leaves the
    /// first's question asked.
    #[gpui_kit::test]
    fn an_agent_changed_is_asked_again_whatever_is_written_next(cx: &mut TestAppContext) {
        let agents = Fixture::new("asked", cx);
        agents.run_an_engine(cx);
        agents.store.update(cx, |store, cx| {
            assert_eq!(store.check_of("mine"), None);
            let args = ["--list".to_owned()];
            store.change(|file| file.set_args("mine", Some(&args)), cx).unwrap();
            store
                .change(|file| file.set_command("mine", Some(&this_program())), cx)
                .unwrap();
            store.make_default("mine", cx).unwrap();
            assert_eq!(store.check_of("mine"), Some(&AgentCheck::Checking));
        });
    }

    #[gpui_kit::test]
    async fn an_agent_is_asked_again_once_its_secret_is_replaced(cx: &mut TestAppContext) {
        let agents = Fixture::new("replaced", cx);
        agents.keep("wrong", cx).await.unwrap();
        agents.store.update(cx, |store, cx| {
            store
                .change(|file| file.set_args("mine", Some(&["--list".to_owned()])), cx)
                .unwrap();
            store
                .change(|file| file.set_command("mine", Some(&this_program())), cx)
                .unwrap();
        });
        agents.run_an_engine(cx);
        assert_eq!(
            agents.store.read_with(cx, |store, _| store.check_of("mine").cloned()),
            None
        );
        agents.keep("right", cx).await.unwrap();
        assert!(agents.store.read_with(cx, |store, _| store.check_of("mine").is_some()));
    }

    #[gpui_kit::test]
    fn an_engine_started_again_has_the_agents_of_the_file(cx: &mut TestAppContext) {
        let agents = Fixture::new("restarted", cx);
        agents.run_an_engine(cx);
        std::fs::write(
            agents.folder.join("agents.toml"),
            "version = 2\n\n[[agent]]\nid = \"other\"\nname = \"Other\"\ncommand = \"other-acp\"\n",
        )
        .unwrap();
        agents.run_an_engine(cx);
        agents.store.read_with(cx, |store, _| {
            assert!(store.get("other").is_some(), "added by hand");
            assert!(store.get("mine").is_none(), "removed by hand");
        });
    }

    /// "Check again" on an agent installed since: its program is started once.
    #[cfg(unix)]
    #[gpui_kit::test]
    fn an_agent_installed_since_is_asked_once(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt as _;

        let agents = Fixture::new("installed", cx);
        let (program, starts) = (agents.folder.join("mine-acp"), agents.folder.join("starts"));
        agents.store.update(cx, |store, cx| {
            store
                .change(
                    |file| file.set_command("mine", Some(&program.display().to_string())),
                    cx,
                )
                .unwrap();
        });
        agents.run_an_engine(cx);
        // What it looks up as the app starts is over.
        cx.run_until_parked();
        agents
            .store
            .read_with(cx, |store, _| assert!(!store.installed("mine"), "not yet"));

        std::fs::write(&program, format!("#!/bin/sh\necho started >> '{}'\n", starts.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        agents.store.update(cx, |store, cx| store.look_again("mine", cx));
        let answered = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            agents.store.read_with(cx, |store, _| {
                matches!(
                    store.check_of("mine"),
                    Some(AgentCheck::Failed(_) | AgentCheck::Said(_))
                )
            })
        };
        for _ in 0..500 {
            if answered(cx) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(answered(cx), "it said something, or stopped");
        assert_eq!(std::fs::read_to_string(&starts).unwrap(), "started\n");
    }
}
