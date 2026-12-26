//! What Gargouille knows of the AI providers: what `providers.toml` lists and which keys the
//! keychain holds, as the running engine reads them; what each one's last test found; the model of
//! Gargouille's own calls; a sign-in under way. Every change goes through the engine, which keeps
//! the file and the keychain together.
//!
//! It knows no window: what goes wrong is what a change returns, for its caller to say.

use std::collections::HashMap;

use futures::channel::oneshot;
use gargouille_engine::{
    ApiForm, ApiKey, ConfiguredProvider, Handle, KeyChange, KnownProvider, ModelChoice, Models, NewProvider,
    ProviderTest, Providers, Role,
};
use gpui_kit::{Context, Entity, SharedString, Task};

use super::AgentsStore;
use super::changing::{Answer, Changing, Turns, at_once, unless_lost};
use crate::common::words::id_from;
use crate::text;

/// What a test of a provider said, asked to the running engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProviderCheck {
    /// Being asked.
    Testing,
    /// What it found, form by form.
    Tested(ProviderTest),
    /// The engine could not test it: why.
    Failed(SharedString),
}

/// A sign-in to a known provider in the browser.
pub(crate) struct SigningIn {
    /// The provider signed in to.
    pub(crate) known: &'static KnownProvider,
    /// Where it stands.
    pub(crate) state: SignInState,
}

/// Where a sign-in stands.
pub(crate) enum SignInState {
    /// The browser is at the provider's page.
    Waiting {
        /// Held: dropping it gives the sign-in up.
        _task: Task<()>,
    },
    /// It gave no key: why.
    Failed(SharedString),
}

/// A model chosen while another is written (none: "None"), written next.
struct Queued {
    choice: Option<ModelChoice>,
    answer: Answer,
}

/// The AI providers, shared by the settings' pages.
pub struct ProvidersStore {
    /// The coding agents: those through a provider are asked again once it changed.
    agents: Entity<AgentsStore>,
    /// The running engine's providers, when it started.
    running: Option<Providers>,
    /// The providers, as the running engine read them, or why it could not; `None` until it
    /// answered.
    providers: Option<Result<Vec<ConfiguredProvider>, SharedString>>,
    /// Asking the running engine for them.
    listing: Option<Task<()>>,
    /// What each one's last test found, with the running engine.
    checks: HashMap<String, ProviderCheck>,
    /// The tests in flight, by provider; a new one replaces (cancels) the last.
    checking: HashMap<String, Task<()>>,
    /// The providers being added, changed and removed: one after the other.
    turns: Turns,
    /// Asking the engine for the page of a signed-in key, to open it.
    opening_key_page: Option<Task<()>>,
    /// A sign-in to a known provider in the browser, or why the last one gave no key.
    signing_in: Option<SigningIn>,
    /// The models of Gargouille's own calls (`providers.toml`'s `[models]`), as the running
    /// engine read them with the providers.
    models: Models,
    /// The default of `models` being written, and its writing.
    choosing: Option<(Option<ModelChoice>, Task<()>)>,
    /// The model chosen while another was written: written next.
    queued: Option<Queued>,
}

impl std::fmt::Debug for ProvidersStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvidersStore")
            .field("checks", &self.checks)
            .finish_non_exhaustive()
    }
}

/// Why nothing is changed without an engine.
fn no_engine() -> SharedString {
    text("settings.provider.test.no_engine")
}

/// Whether `a` and `b` are the same model of the same provider (the form and the tokens aside).
fn same_model(a: Option<&ModelChoice>, b: Option<&ModelChoice>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.provider == b.provider && a.model == b.model,
        (None, None) => true,
        _ => false,
    }
}

impl ProvidersStore {
    /// The AI providers, with no engine yet; `agents` reach their models through them.
    pub(crate) fn new(agents: Entity<AgentsStore>) -> Self {
        Self {
            agents,
            running: None,
            providers: None,
            listing: None,
            checks: HashMap::new(),
            checking: HashMap::new(),
            turns: Turns::default(),
            opening_key_page: None,
            signing_in: None,
            models: Models::default(),
            choosing: None,
            queued: None,
        }
    }

    /// The engine started, or stopped: what was asked of the last one goes with it (a removal or a
    /// sign-in it did not finish says nothing).
    pub(crate) fn set_engine(&mut self, running: Option<Providers>, cx: &mut Context<Self>) {
        *self = Self {
            running,
            ..Self::new(self.agents.clone())
        };
        cx.notify();
    }

    // What is known.

    /// Whether an engine runs: without one, nothing is known of the providers.
    pub(crate) fn has_engine(&self) -> bool {
        self.running.is_some()
    }

    /// The providers as the running engine read them, or why they could not be; `None` until it
    /// answered.
    pub(crate) fn all(&self) -> Option<&Result<Vec<ConfiguredProvider>, SharedString>> {
        self.providers.as_ref()
    }

    /// The providers listed; none before.
    fn listed(&self) -> &[ConfiguredProvider] {
        match &self.providers {
            Some(Ok(providers)) => providers,
            _ => &[],
        }
    }

    /// The provider `id`, if it was listed.
    pub(crate) fn get(&self, id: &str) -> Option<&ConfiguredProvider> {
        self.listed().iter().find(|listed| listed.provider.id == id)
    }

    /// What the last test of provider `id` said.
    pub(crate) fn check_of(&self, id: &str) -> Option<&ProviderCheck> {
        self.checks.get(id)
    }

    /// The sign-in under way, or why the last one gave no key.
    pub(crate) fn signing_in(&self) -> Option<&SigningIn> {
        self.signing_in.as_ref()
    }

    /// The provider whose key a sign-in to `known` gave, if the keychain still holds it.
    pub(crate) fn signed_in(&self, known: &KnownProvider) -> Option<&ConfiguredProvider> {
        self.listed()
            .iter()
            .find(|listed| listed.has_key && listed.provider.sign_in.as_deref() == Some(known.id))
    }

    /// The model chosen for Gargouille's own calls: the one being written or waiting to be, else
    /// `[models]`'s default as written.
    pub(crate) fn own_model(&self) -> Option<&ModelChoice> {
        match (&self.queued, &self.choosing) {
            (Some(Queued { choice, .. }), _) | (None, Some((choice, _))) => choice.as_ref(),
            (None, None) => self.models.default.as_ref(),
        }
    }

    /// Whether `providers.toml` leaves the briefs out.
    pub(crate) fn briefs_off(&self) -> bool {
        self.models.off.contains(&Role::Brief)
    }

    /// The model `providers.toml` gives the briefs alone, if it does.
    pub(crate) fn briefs_own_model(&self) -> Option<&ModelChoice> {
        self.models.roles.get(&Role::Brief)
    }

    /// Whether the briefs take a model of provider `id` as `providers.toml` is written. A choice
    /// not written yet is not theirs: what says what uses a provider follows the file, not
    /// [`Self::own_model`].
    pub(crate) fn writes_briefs(&self, id: &str) -> bool {
        self.models
            .for_role(Role::Brief)
            .is_some_and(|choice| choice.provider == id)
    }

    /// Whether removing provider `id` turns the briefs off. A prediction: a choice being written,
    /// or waiting to be, lands first (the engine makes one change of `providers.toml` at a time,
    /// in order), so it counts, as [`Self::own_model`] says. The briefs are on, and every model
    /// they could take then names it (its models go with it).
    pub(crate) fn briefs_off_without(&self, id: &str) -> bool {
        if self.briefs_off() {
            return false;
        }
        let own = self.briefs_own_model();
        let default = self.own_model();
        if own.or(default).is_none() {
            return false;
        }
        let elsewhere = |choice: Option<&ModelChoice>| choice.is_some_and(|choice| choice.provider != id);
        !elsewhere(own) && !elsewhere(default)
    }

    // Reading and testing them.

    /// Asks the running engine for the providers, and tests each, once per engine: what shows them
    /// asks for it.
    pub(crate) fn list_once(&mut self, cx: &mut Context<Self>) {
        if self.providers.is_none() && self.listing.is_none() {
            self.list(cx);
        }
    }

    /// Asks the running engine for the providers again; each one not tested yet with this engine
    /// is tested once they are listed.
    fn list(&mut self, cx: &mut Context<Self>) {
        let Some(running) = &self.running else { return };
        let (call, models) = (running.list(), running.models());
        self.listing = Some(cx.spawn(async move |store, cx| {
            let listed = call.await.map_err(|error| SharedString::from(error.to_string()));
            let models = models.await;
            let _ = store.update(cx, |store, cx| {
                match models {
                    Ok(models) => store.models = models,
                    // The providers say why the file cannot be read.
                    Err(error) => tracing::warn!("cannot read the models of providers.toml: {error}"),
                }
                store.providers = Some(listed);
                store.listing = None;
                let untested: Vec<String> = store
                    .listed()
                    .iter()
                    .map(|listed| listed.provider.id.clone())
                    .filter(|id| !store.checks.contains_key(id))
                    .collect();
                for id in untested {
                    store.check(&id, cx);
                }
                cx.notify();
            });
        }));
    }

    /// Tests provider `id` with its stored key: the "Test connection". The forms it found are
    /// recorded by the engine.
    pub(crate) fn check(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(running) = &self.running else {
            let failed = ProviderCheck::Failed(no_engine());
            self.checks.insert(id.to_owned(), failed);
            cx.notify();
            return;
        };
        let call = running.test(id.to_owned());
        let key = id.to_owned();
        let task = cx.spawn(async move |store, cx| {
            let outcome = call.await;
            let _ = store.update(cx, |store, cx| {
                let check = match outcome {
                    Ok(test) => {
                        // What the engine recorded: an edit starts from it, not from the list as
                        // it was read.
                        if let Some(Ok(providers)) = &mut store.providers
                            && let Some(listed) = providers.iter_mut().find(|listed| listed.provider.id == key)
                        {
                            listed.provider.forms = test.recorded(&listed.provider.forms);
                        }
                        ProviderCheck::Tested(test)
                    }
                    Err(error) => ProviderCheck::Failed(error.to_string().into()),
                };
                store.checking.remove(&key);
                store.checks.insert(key, check);
                cx.notify();
            });
        });
        self.checks.insert(id.to_owned(), ProviderCheck::Testing);
        self.checking.insert(id.to_owned(), task);
        cx.notify();
    }

    /// Asks the running engine to test provider `id` as it is saved, for a form that shows what it
    /// finds: the forms it found are recorded. None without an engine.
    pub(crate) fn test_saved(&self, id: &str) -> Option<Handle<ProviderTest>> {
        self.running.as_ref().map(|running| running.test(id.to_owned()))
    }

    /// Asks the running engine to test a provider that is not saved, at `url` with `key`: nothing
    /// is stored. None without an engine.
    pub(crate) fn test_new(&self, url: String, key: Option<ApiKey>) -> Option<Handle<ProviderTest>> {
        self.running.as_ref().map(|running| running.test_new(url, key))
    }

    // Changing them.

    /// Adds a provider called `name` at `url`, speaking `forms`, its `key` in the keychain, `test`
    /// being what a test found for it (none: it is tested once listed).
    pub(crate) fn add(
        &mut self,
        name: String,
        url: String,
        forms: Vec<ApiForm>,
        key: Option<ApiKey>,
        test: Option<ProviderTest>,
        cx: &mut Context<Self>,
    ) -> Changing {
        self.save(
            async move |running| {
                // The ids taken as the file is now: another may have come since it was listed.
                let taken: Vec<String> = running
                    .list()
                    .await?
                    .into_iter()
                    .map(|listed| listed.provider.id)
                    .collect();
                let id = id_from(&name, "provider", &taken);
                let provider = NewProvider {
                    id: id.clone(),
                    name,
                    url,
                    forms,
                };
                running.add(provider, key).await?;
                Ok(id)
            },
            test,
            cx,
        )
    }

    /// Changes provider `provider.id` to `provider`, and its key as `key` says, `test` being what a
    /// test found for it so (none: it is tested again once listed).
    pub(crate) fn edit(
        &mut self,
        provider: NewProvider,
        key: KeyChange,
        test: Option<ProviderTest>,
        cx: &mut Context<Self>,
    ) -> Changing {
        self.save(
            async move |running| {
                let id = provider.id.clone();
                running.edit(provider, key).await?;
                Ok(id)
            },
            test,
            cx,
        )
    }

    /// Saves a provider with `write`, which says its id, then reads them again.
    fn save(
        &mut self,
        write: impl AsyncFnOnce(Providers) -> gargouille_engine::Result<String> + 'static,
        test: Option<ProviderTest>,
        cx: &mut Context<Self>,
    ) -> Changing {
        let Some(running) = self.running.clone() else {
            return at_once(Err(no_engine()));
        };
        self.turns.take(
            async move |store: Entity<Self>, cx| {
                let id = write(running).await.map_err(|error| error.to_string())?;
                store.update(cx, |store, cx| store.saved(&id, test, cx));
                Ok(())
            },
            // The engine stopped: whether it was saved is not known, the form stays to try again.
            Err(no_engine()),
            cx,
        )
    }

    /// Provider `id` was added or changed, `test` being what was found for it as saved (none: it
    /// is tested again once listed).
    fn saved(&mut self, id: &str, test: Option<ProviderTest>, cx: &mut Context<Self>) {
        self.checking.remove(id);
        match test {
            Some(test) => {
                self.checks.insert(id.to_owned(), ProviderCheck::Tested(test));
            }
            None => {
                self.checks.remove(id);
            }
        }
        self.list(cx);
        self.agents.update(cx, |agents, cx| agents.provider_changed(id, cx));
    }

    /// Removes provider `id`, and its key. The agents through it are asked again: they reach no
    /// model any more.
    pub(crate) fn remove(&mut self, id: &str, cx: &mut Context<Self>) -> Changing {
        let Some(running) = self.running.clone() else {
            return at_once(Err(no_engine()));
        };
        let id = id.to_owned();
        self.turns.take(
            async move |store: Entity<Self>, cx| {
                let removed = running.remove(id.clone()).await;
                store.update(cx, |store, cx| {
                    if removed.is_ok() {
                        store.checks.remove(&id);
                        store.checking.remove(&id);
                        store.agents.update(cx, |agents, cx| agents.provider_changed(&id, cx));
                    }
                    store.list(cx);
                });
                removed.map_err(|error| error.to_string().into())
            },
            // The engine stopped before it was done: the next one lists what there is.
            Ok(()),
            cx,
        )
    }

    /// Opens the page where the user manages (revokes) the key provider `id` signed in for. It
    /// changes nothing: it waits for no change.
    pub(crate) fn manage_key(&mut self, id: &str, cx: &mut Context<Self>) -> Changing {
        let Some(running) = &self.running else {
            return at_once(Err(no_engine()));
        };
        let call = running.key_page(id.to_owned());
        let (answer, answered) = oneshot::channel();
        self.opening_key_page = Some(cx.spawn(async move |store, cx| {
            let page = call.await;
            let _ = store.update(cx, |store, cx| match &page {
                Ok(Some(page)) => cx.open_url(page),
                // Its key went since it was listed: read again, the provider says so.
                Ok(None) => store.list(cx),
                Err(_) => {}
            });
            let _ = answer.send(page.map(drop).map_err(|error| error.to_string().into()));
        }));
        unless_lost(answered, Ok(()))
    }

    /// Sets the model of Gargouille's own calls (`[models]`'s default, which the briefs, the
    /// suggested actions and the next prompts take) to `choice`, or removes it (none): the briefs
    /// follow at once. Chosen already, nothing is written.
    /// One write at a time: a choice made while one is written waits for it, the last one
    /// only, so that the file ends with the last choice.
    pub(crate) fn choose_model(&mut self, choice: Option<ModelChoice>, cx: &mut Context<Self>) -> Changing {
        let Some(running) = self.running.clone() else {
            return at_once(Err(no_engine()));
        };
        if same_model(self.own_model(), choice.as_ref()) {
            return at_once(Ok(()));
        }
        let (answer, answered) = oneshot::channel();
        if self.choosing.is_some() {
            self.queued = Some(Queued { choice, answer });
            cx.notify();
        } else {
            self.write_model(running, choice, answer, cx);
        }
        // One that another choice took the place of says nothing.
        unless_lost(answered, Ok(()))
    }

    fn write_model(&mut self, running: Providers, choice: Option<ModelChoice>, answer: Answer, cx: &mut Context<Self>) {
        let call = running.set_model(None, choice.clone());
        let chosen = choice.clone();
        let task = cx.spawn(async move |store, cx| {
            let written = call.await;
            let _ = store.update(cx, |store, cx| {
                if written.is_ok() {
                    // As the file says now: shown until the models are read again.
                    store.models.default = chosen;
                }
                store.choosing = None;
                match store.queued.take() {
                    Some(next) if !same_model(next.choice.as_ref(), store.models.default.as_ref()) => {
                        store.write_model(running, next.choice, next.answer, cx);
                    }
                    _ => store.list(cx),
                }
                cx.notify();
            });
            let _ = answer.send(written.map_err(|error| error.to_string().into()));
        });
        self.choosing = Some((choice, task));
        cx.notify();
    }

    // Signing in to one.

    /// Signs in to `known`: the engine listens on this machine, the browser opens the provider's
    /// page, and the key it gives once the user approved is stored as a provider's. A sign-in
    /// already under way is replaced (its listener closes).
    pub(crate) fn sign_in(&mut self, known: &'static KnownProvider, cx: &mut Context<Self>) {
        let Some(running) = &self.running else { return };
        let start = running.sign_in(known.id.to_owned());
        let task = cx.spawn(async move |store, cx| {
            let signed_in = async {
                let sign_in = start.await?;
                // Kept while the browser is away: dropping it closes the listener.
                let _ = store.update(cx, |_, cx| cx.open_url(&sign_in.url));
                sign_in.done.await
            }
            .await;
            let _ = store.update(cx, |store, cx| {
                match signed_in {
                    Ok(id) => {
                        store.signing_in = None;
                        store.saved(&id, None, cx);
                    }
                    Err(error) => {
                        store.signing_in = Some(SigningIn {
                            known,
                            state: SignInState::Failed(error.to_string().into()),
                        });
                    }
                }
                cx.notify();
            });
        });
        self.signing_in = Some(SigningIn {
            known,
            state: SignInState::Waiting { _task: task },
        });
        cx.notify();
    }

    /// Gives the sign-in under way up, and forgets why the last one failed.
    pub(crate) fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.signing_in = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::Arc;

    use gargouille_platform::{ProgramPath, Programs};
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::super::fixture::{Memory, engine};
    use super::*;

    /// Refused at once: nothing listens there.
    const NOWHERE: &str = "http://127.0.0.1:9";

    /// A store on an engine whose files are in a folder of the test's own, removed with it.
    struct Fixture {
        folder: PathBuf,
        store: Entity<ProvidersStore>,
        /// What the store does not keep running.
        _engine: Arc<gargouille_engine::Engine>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Fixture {
        /// `name`: the test's, no other's.
        fn new(name: &str, cx: &mut TestAppContext) -> Self {
            // The engine answers from its own threads.
            cx.executor().allow_parking();
            let folder = std::env::temp_dir().join(format!("gargouille-providers-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let vault = Arc::new(Memory::default());
            let programs = Programs::fixed(ProgramPath::new(OsString::new(), None));
            let (file, keychain) = (folder.join("agents.toml"), Arc::clone(&vault));
            let agents = cx.new(|cx| AgentsStore::new(file, keychain, programs, cx));
            let store = cx.new(|_| ProvidersStore::new(agents));
            let engine = engine(&folder, &vault);
            store.update(cx, |store, cx| store.set_engine(Some(engine.providers()), cx));
            Self {
                folder,
                store,
                _engine: engine,
            }
        }

        /// Adds a provider called `name`, which a test found nothing for.
        fn add(&self, name: &str, cx: &mut TestAppContext) -> Changing {
            self.store.update(cx, |store, cx| {
                store.add(name.into(), NOWHERE.into(), Vec::new(), None, Some(nothing_found()), cx)
            })
        }

        /// Waits until `holds` of the store.
        fn wait(&self, cx: &mut TestAppContext, holds: impl Fn(&ProvidersStore) -> bool) {
            for _ in 0..500 {
                cx.run_until_parked();
                if self.store.read_with(cx, |store, _| holds(store)) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("it never held");
        }

        fn file(&self) -> String {
            std::fs::read_to_string(self.folder.join("providers.toml")).unwrap_or_default()
        }
    }

    /// A test that found nothing.
    fn nothing_found() -> ProviderTest {
        ProviderTest {
            openai: gargouille_engine::FormTest::NotFound,
            anthropic: gargouille_engine::FormTest::NotFound,
        }
    }

    /// The model `model` of provider `mine`.
    fn model(model: &str) -> ModelChoice {
        ModelChoice {
            provider: "mine".into(),
            model: model.into(),
            form: None,
            max_tokens: None,
        }
    }

    #[gpui_kit::test]
    async fn a_provider_added_is_listed_with_what_its_test_found_under_an_id_of_its_own(cx: &mut TestAppContext) {
        let providers = Fixture::new("added", cx);
        assert_eq!(providers.add("Mine", cx).await, Ok(()));
        assert_eq!(providers.add("Mine", cx).await, Ok(()));
        providers.wait(cx, |store| store.get("mine").is_some() && store.get("mine-2").is_some());
        providers.store.read_with(cx, |store, _| {
            assert!(
                matches!(store.check_of("mine"), Some(ProviderCheck::Tested(_))),
                "not tested again"
            );
        });
    }

    /// Two of a name, neither waited for: the second takes its id once the first has its own.
    #[gpui_kit::test]
    fn providers_nobody_waits_for_are_added_in_turn(cx: &mut TestAppContext) {
        let providers = Fixture::new("left", cx);
        drop(providers.add("Mine", cx));
        drop(providers.add("Mine", cx));
        providers.wait(cx, |store| store.get("mine").is_some() && store.get("mine-2").is_some());
    }

    #[gpui_kit::test]
    async fn a_provider_changed_then_removed_leaves_nothing_of_it(cx: &mut TestAppContext) {
        let providers = Fixture::new("gone", cx);
        providers.add("Mine", cx).await.unwrap();
        let (changed, removed) = providers.store.update(cx, |store, cx| {
            let provider = NewProvider {
                id: "mine".into(),
                name: "Mine again".into(),
                url: NOWHERE.into(),
                forms: Vec::new(),
            };
            (
                store.edit(provider, KeyChange::Keep, Some(nothing_found()), cx),
                store.remove("mine", cx),
            )
        });
        assert_eq!((changed.await, removed.await), (Ok(()), Ok(())));
        providers.wait(cx, |store| store.listing.is_none());
        providers.store.read_with(cx, |store, _| {
            assert!(store.get("mine").is_none() && store.check_of("mine").is_none());
        });
    }

    /// What an agent through it said is of the provider: asked again, it says that it is gone.
    #[gpui_kit::test]
    async fn the_agents_through_a_provider_removed_are_asked_again(cx: &mut TestAppContext) {
        let providers = Fixture::new("agents", cx);
        providers.add("Mine", cx).await.unwrap();
        let agents = providers.store.read_with(cx, |store, _| store.agents.clone());
        agents.update(cx, |agents, cx| {
            let agent = gargouille_engine::NewAgent {
                id: "helper".into(),
                name: "Helper".into(),
                command: std::env::current_exe().unwrap().display().to_string(),
                args: Vec::new(),
                env: Vec::new(),
            };
            agents.change(|file| file.set_agent(&agent), cx).unwrap();
            agents.choose_provider("helper", Some("mine"), cx).unwrap();
            // It has no engine here: what it says is that.
            agents.check("helper", cx);
            assert!(agents.check_of("helper").is_some());
        });
        cx.run_until_parked();
        let asked = std::rc::Rc::new(std::cell::Cell::new(false));
        let told = std::rc::Rc::clone(&asked);
        let _asked = cx.update(|cx| cx.observe(&agents, move |_, _| told.set(true)));
        let removed = providers.store.update(cx, |store, cx| store.remove("mine", cx));
        assert_eq!(removed.await, Ok(()));
        cx.run_until_parked();
        assert!(asked.get());
    }

    #[gpui_kit::test]
    async fn a_change_that_is_refused_says_why(cx: &mut TestAppContext) {
        let providers = Fixture::new("refused", cx);
        let removed = providers.store.update(cx, |store, cx| store.remove("nobody", cx));
        assert!(removed.await.is_err());
    }

    #[gpui_kit::test]
    async fn without_an_engine_a_provider_is_not_saved_and_nothing_is_known(cx: &mut TestAppContext) {
        let providers = Fixture::new("engine", cx);
        providers.add("Mine", cx).await.unwrap();
        providers.wait(cx, |store| store.get("mine").is_some());
        providers.store.update(cx, |store, cx| store.set_engine(None, cx));
        providers.store.read_with(cx, |store, _| {
            assert!(!store.has_engine() && store.all().is_none() && store.check_of("mine").is_none());
        });
        assert!(providers.add("Other", cx).await.is_err());
        let chosen = providers
            .store
            .update(cx, |store, cx| store.choose_model(Some(model("one")), cx));
        assert!(chosen.await.is_err());
        assert!(!providers.file().contains("Other"));
    }

    #[gpui_kit::test]
    async fn of_the_models_chosen_in_a_row_the_last_one_is_written(cx: &mut TestAppContext) {
        let providers = Fixture::new("models", cx);
        providers.add("Mine", cx).await.unwrap();
        let (first, replaced, last) = providers.store.update(cx, |store, cx| {
            let chosen = ["one", "two", "three"].map(|name| store.choose_model(Some(model(name)), cx));
            assert_eq!(store.own_model(), Some(&model("three")), "shown before it is written");
            chosen.into()
        });
        assert_eq!((first.await, replaced.await, last.await), (Ok(()), Ok(()), Ok(())));
        let file = providers.file();
        assert!(file.contains("three") && !file.contains("two"), "{file}");
        providers.store.read_with(cx, |store, _| {
            assert!(store.writes_briefs("mine") && store.briefs_off_without("mine"));
        });
    }
}
