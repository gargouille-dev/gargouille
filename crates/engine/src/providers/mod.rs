//! LLM providers ([`gargouille_llm`]): `providers.toml` changed in place, each provider's key in
//! the keychain (`provider/<id>`), tests per API form. One change at a time: the file and the
//! keychain are changed together under one lock.
//!
//! They stand on their own: they know neither the agents nor the briefs. The engine gives them
//! what says who uses a provider ([`UsedBy`]), and follows what they tell when `[models]` changed.

mod sign_in;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use gargouille_llm::{
    ApiForm, ApiKey, ModelChoice, Models, NewProvider, ProviderConfig, ProviderTest, ProvidersConfig, ProvidersFile,
    Role, account, authorization, probe,
};
use gargouille_source::http::Transport;
use tokio::sync::{mpsc, oneshot};

pub use self::sign_in::SignInStarted;
use crate::{Connect, Error, Handle, Result, TokenStore};

/// A provider as configured, and whether its key is in the keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredProvider {
    /// What `providers.toml` says.
    pub provider: ProviderConfig,
    /// Its key is in the keychain (a local provider may take none).
    pub has_key: bool,
}

/// What an edit does to a provider's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyChange {
    /// Leaves it as it is.
    Keep,
    /// Stores this one instead.
    Replace(ApiKey),
    /// Removes it: the provider takes no key.
    Remove,
}

impl From<gargouille_llm::Error> for Error {
    fn from(error: gargouille_llm::Error) -> Self {
        match error {
            gargouille_llm::Error::Config(message) => Self::Config(message),
        }
    }
}

/// Who uses provider `id`, by name (the agents reaching their model through it): it is not
/// removed under them.
pub(crate) type UsedBy = Box<dyn Fn(&str) -> Vec<String> + Send + Sync>;

/// `[models]` changed: dropped once what follows it is told, which the change waits for.
pub(crate) type ModelsChanged = oneshot::Sender<()>;

/// The LLM providers of an engine ([`crate::Engine::providers`]), for its frontends; cheap to clone.
/// It does not hold the engine: once that one stopped, every call fails with [`Error::Stopped`].
#[derive(Clone)]
pub struct Providers {
    registry: Arc<Registry>,
    runtime: tokio::runtime::Handle,
}

impl std::fmt::Debug for Providers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Providers").finish_non_exhaustive()
    }
}

impl Providers {
    /// The providers of `registry`, their calls run on `runtime`.
    pub(crate) fn new(registry: Arc<Registry>, runtime: tokio::runtime::Handle) -> Self {
        Self { registry, runtime }
    }

    fn spawn<T: Send + 'static, F: Future<Output = Result<T>> + Send + 'static>(
        &self,
        work: impl FnOnce(Arc<Registry>) -> F,
    ) -> Handle<T> {
        Handle::spawn(&self.runtime, work(Arc::clone(&self.registry)))
    }

    /// The LLM providers of `providers.toml`, in its order, and whether each one's key is in the
    /// keychain. Read anew at each call.
    pub fn list(&self) -> Handle<Vec<ConfiguredProvider>> {
        self.spawn(async move |registry| registry.list().await)
    }

    /// Adds `provider` to `providers.toml` (its URL stored without `/v1`), its `key` in the
    /// keychain (none, or an empty one: the provider takes none). Nothing changes when it is
    /// refused (its id taken, its URL not a provider's…).
    pub fn add(&self, provider: NewProvider, key: Option<ApiKey>) -> Handle<()> {
        self.spawn(async move |registry| registry.add(provider, key).await)
    }

    /// Changes provider `provider.id`'s name, URL and forms where it is in `providers.toml` (the
    /// user's comments stay), and its key as `key` says. [`Error::UnknownProvider`] when there is
    /// none.
    pub fn edit(&self, provider: NewProvider, key: KeyChange) -> Handle<()> {
        self.spawn(async move |registry| registry.edit(provider, key).await)
    }

    /// Removes provider `id` from `providers.toml`, and its key from the keychain.
    /// [`Error::UnknownProvider`] when there is none, [`Error::ProviderInUse`] while agents reach
    /// their model through it.
    pub fn remove(&self, id: String) -> Handle<()> {
        self.spawn(async move |registry| registry.remove(id).await)
    }

    /// Tests provider `id` with its stored key: its models in each API form. The forms it got an
    /// answer for are recorded in `providers.toml` (one it could not reach stays as it was).
    /// [`Error::UnknownProvider`] when there is none.
    pub fn test(&self, id: String) -> Handle<ProviderTest> {
        self.spawn(async move |registry| registry.test(id).await)
    }

    /// Tests a provider that is not in `providers.toml` (yet): at `url` (with or without `/v1`),
    /// with `key`. Nothing is stored or logged.
    pub fn test_new(&self, url: String, key: Option<ApiKey>) -> Handle<ProviderTest> {
        self.spawn(async move |registry| registry.test_new(url, key).await)
    }

    /// Starts a sign-in to the provider known by name `known` ([`gargouille_llm::KnownProvider`]) in the user's
    /// browser: the page to open, and the provider its key is stored for once they approved.
    /// Nothing leaves this machine but to that provider: the browser comes back to a listener on
    /// the loopback interface, closed when the sign-in ends or is given up
    /// ([`SignInStarted::done`] dropped). [`Error::SignIn`] when `known` has no sign-in.
    pub fn sign_in(&self, known: String) -> Handle<SignInStarted> {
        self.spawn(async move |registry| sign_in::start(registry, known).await)
    }

    /// The page where the user manages (revokes) the key provider `id` signed in for; `None` when
    /// its key was typed, or is gone. Removing a provider never revokes its key: only its owner
    /// can, on that page.
    pub fn key_page(&self, id: String) -> Handle<Option<String>> {
        self.spawn(async move |registry| sign_in::key_page(&registry, &id).await)
    }

    /// The models of Gargouille's own calls, as `providers.toml`'s `[models]` says. Read anew at
    /// each call.
    pub fn models(&self) -> Handle<Models> {
        self.spawn(async move |registry| Ok(registry.config().await?.models))
    }

    /// Sets the model of `role`'s calls (none: the default, which every role without its own
    /// takes) in `providers.toml`'s `[models]` to `choice`, or removes it (none); the rest of the
    /// file stays. The engine follows at once: a round of briefs runs, and a
    /// [`crate::Changed::Models`] change is published. [`Error::UnknownProvider`] when `choice`'s provider is not in the file.
    pub fn set_model(&self, role: Option<Role>, choice: Option<ModelChoice>) -> Handle<()> {
        self.spawn(async move |registry| registry.set_model(role, choice).await)
    }
}

/// `providers.toml` and the providers' keys: read and changed as one, whoever asks (the
/// frontends, the agents through a provider, Gargouille's own calls).
pub(crate) struct Registry {
    /// `providers.toml`.
    path: PathBuf,
    /// Where the keys are.
    tokens: Arc<dyn TokenStore>,
    /// How providers are reached.
    llm: Arc<dyn Connect>,
    /// Who would lose a provider removed.
    used_by: UsedBy,
    /// Told each time `[models]` changed.
    models_changed: mpsc::UnboundedSender<ModelsChanged>,
    /// Held while the file and the keychain change together.
    changing: tokio::sync::Mutex<()>,
    /// Each provider's revision ([`Registry::revision`]).
    revisions: Mutex<HashMap<String, u64>>,
}

/// An empty key is no key.
fn given(key: Option<ApiKey>) -> Option<ApiKey> {
    key.filter(|key| !key.expose().is_empty())
}

/// Fails with [`Error::UnknownProvider`] when `config` has no provider `id`.
fn known(config: &ProvidersConfig, id: &str) -> Result<()> {
    config
        .provider(id)
        .map(|_| ())
        .ok_or_else(|| Error::UnknownProvider(id.to_owned()))
}

impl Registry {
    /// The providers of the file at `path`, their keys in `tokens`, reached through `llm`; and what
    /// tells each time `[models]` changed.
    pub(crate) fn new(
        path: PathBuf,
        tokens: Arc<dyn TokenStore>,
        llm: Arc<dyn Connect>,
        used_by: UsedBy,
    ) -> (Self, mpsc::UnboundedReceiver<ModelsChanged>) {
        let (models_changed, changes) = mpsc::unbounded_channel();
        let registry = Self {
            path,
            tokens,
            llm,
            used_by,
            models_changed,
            changing: tokio::sync::Mutex::new(()),
            revisions: Mutex::default(),
        };
        (registry, changes)
    }

    /// Runs a call on `providers.toml` on the blocking pool.
    async fn file<T: Send + 'static>(&self, call: impl FnOnce(PathBuf) -> Result<T> + Send + 'static) -> Result<T> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || call(path))
            .await
            .map_err(|_| Error::Stopped)?
    }

    /// The file, read anew.
    pub(crate) async fn config(&self) -> Result<ProvidersConfig> {
        self.file(|path| Ok(ProvidersConfig::load(&path)?)).await
    }

    /// Provider `id` and its key, read as one change left them: never a URL with the key of another
    /// (an edit replaces the key, then the file). `None` when it is not in the file.
    pub(crate) async fn configured(&self, id: &str) -> Result<Option<(ProviderConfig, Option<ApiKey>)>> {
        let _changing = self.changing.lock().await;
        let Some(provider) = self.config().await?.provider(id).cloned() else {
            return Ok(None);
        };
        Ok(Some((provider, self.key(id).await?)))
    }

    /// Provider `id`'s key, if the keychain holds one.
    async fn key(&self, id: &str) -> Result<Option<ApiKey>> {
        Ok(given(self.tokens.get(&account(id)).await?.map(ApiKey::from)))
    }

    /// What `provider` answers with `key`, in each API form.
    pub(crate) async fn probe(&self, provider: &ProviderConfig, key: Option<&ApiKey>) -> ProviderTest {
        probe(self.llm.as_ref(), &provider.url, key).await
    }

    /// Reaches `provider` in `form` with `key`.
    pub(crate) fn connect(
        &self,
        provider: &ProviderConfig,
        form: ApiForm,
        key: Option<&ApiKey>,
    ) -> gargouille_source::Result<Box<dyn Transport>> {
        self.llm.connect(&provider.url, key.map(|key| authorization(form, key)))
    }

    /// Opens the file and applies `change`, without saving: a change refused leaves it as it was.
    async fn changed(
        &self,
        change: impl FnOnce(&mut ProvidersFile, &ProvidersConfig) -> Result<()> + Send + 'static,
    ) -> Result<ProvidersFile> {
        Ok(self.changed_saying(change).await?.0)
    }

    /// [`Registry::changed`], with what `change` says.
    async fn changed_saying<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut ProvidersFile, &ProvidersConfig) -> Result<T> + Send + 'static,
    ) -> Result<(ProvidersFile, T)> {
        self.file(move |path| {
            let mut file = ProvidersFile::open(&path)?;
            let before = file.config()?;
            let said = change(&mut file, &before)?;
            Ok((file, said))
        })
        .await
    }

    async fn save(&self, changed: ProvidersFile) -> Result<()> {
        self.file(move |_| Ok(changed.save()?)).await
    }

    /// Provider `id`'s revision: bumped by every change to it (its entry or its key), so a test
    /// that a change overtook does not record what it found with what is no longer there.
    fn revision(&self, id: &str) -> u64 {
        let revisions = self.revisions.lock().unwrap_or_else(PoisonError::into_inner);
        revisions.get(id).copied().unwrap_or_default()
    }

    fn bump(&self, id: &str) {
        let mut revisions = self.revisions.lock().unwrap_or_else(PoisonError::into_inner);
        *revisions.entry(id.to_owned()).or_default() += 1;
    }

    /// Sets provider `id`'s key as `key` says (none: removed).
    async fn set_key(&self, id: &str, key: Option<&ApiKey>) -> Result<()> {
        match key {
            Some(key) => self.tokens.put(&account(id), key.expose()).await,
            None => self.tokens.remove(&account(id)).await,
        }
    }

    async fn list(&self) -> Result<Vec<ConfiguredProvider>> {
        let config = self.config().await?;
        let mut providers = Vec::with_capacity(config.providers.len());
        for provider in config.providers {
            let has_key = self.key(&provider.id).await?.is_some();
            providers.push(ConfiguredProvider { provider, has_key });
        }
        Ok(providers)
    }

    async fn add(&self, provider: NewProvider, key: Option<ApiKey>) -> Result<()> {
        let _changing = self.changing.lock().await;
        self.add_locked(provider, key, None).await
    }

    /// Stores `key`, which a sign-in to `known` gave, for the provider at `known`'s URL, recorded as
    /// signed in: the one configured, its key replaced, or a new one. Its id. Found and changed
    /// under one lock: an edit, a removal or another sign-in meanwhile cannot make it lose the key
    /// or add the provider twice.
    async fn store_signed_in(&self, known: &'static gargouille_llm::KnownProvider, key: ApiKey) -> Result<String> {
        let _changing = self.changing.lock().await;
        let config = self.config().await?;
        if let Some(configured) = config.providers.iter().find(|provider| provider.url == known.url) {
            let provider = NewProvider {
                id: configured.id.clone(),
                name: configured.name.clone(),
                url: configured.url.clone(),
                forms: configured.forms.clone(),
            };
            self.edit_locked(provider, KeyChange::Replace(key), Some(known.id))
                .await?;
            return Ok(configured.id.clone());
        }
        // Its id may name something else (a gateway the user called so).
        let taken = |id: &str| config.providers.iter().any(|provider| provider.id == id);
        // One more candidate than there are providers: one is free.
        let id = std::iter::once(known.id.to_owned())
            .chain((2..config.providers.len() + 3).map(|number| format!("{}-{number}", known.id)))
            .find(|id| !taken(id))
            .expect("more ids than providers");
        let provider = NewProvider {
            id: id.clone(),
            name: known.name.to_owned(),
            url: known.url.to_owned(),
            forms: known.forms.to_vec(),
        };
        self.add_locked(provider, Some(key), Some(known.id)).await?;
        Ok(id)
    }

    /// Adds `provider`, [`Registry::changing`] held; `sign_in`: the known provider a sign-in gave
    /// its key for.
    async fn add_locked(
        &self,
        provider: NewProvider,
        key: Option<ApiKey>,
        sign_in: Option<&'static str>,
    ) -> Result<()> {
        let id = provider.id.clone();
        let changed = self
            .changed(move |file, _| {
                file.add_provider(&provider)?;
                Ok(file.set_sign_in(&provider.id, sign_in)?)
            })
            .await?;
        self.bump(&id);
        // The key first: a provider in the file never misses the key it was added with.
        let key = given(key);
        if let Some(key) = &key {
            self.tokens.put(&account(&id), key.expose()).await?;
        }
        if let Err(error) = self.save(changed).await {
            if key.is_some() {
                let _ = self.tokens.remove(&account(&id)).await;
            }
            return Err(error);
        }
        Ok(())
    }

    async fn edit(&self, provider: NewProvider, key: KeyChange) -> Result<()> {
        let _changing = self.changing.lock().await;
        self.edit_locked(provider, key, None).await
    }

    /// Edits `provider`, [`Registry::changing`] held; `sign_in`: the known provider a sign-in
    /// gave the new key for.
    async fn edit_locked(&self, provider: NewProvider, key: KeyChange, sign_in: Option<&'static str>) -> Result<()> {
        let id = provider.id.clone();
        // A key typed, or taken away, is no longer the one a sign-in gave; neither is the key of a
        // provider moved to another URL.
        let keeps_sign_in = matches!(key, KeyChange::Keep);
        let changed = self
            .changed(move |file, before| {
                known(before, &provider.id)?;
                let moved = before.provider(&provider.id).is_some_and(|before| {
                    gargouille_llm::normalize_url(&provider.url).ok().as_deref() != Some(&before.url)
                });
                file.edit_provider(&provider)?;
                if sign_in.is_some() || !keeps_sign_in || moved {
                    file.set_sign_in(&provider.id, sign_in)?;
                }
                Ok(())
            })
            .await?;
        self.bump(&id);
        let key = match key {
            KeyChange::Keep => return self.save(changed).await,
            KeyChange::Replace(key) => given(Some(key)),
            KeyChange::Remove => None,
        };
        // The key first, then the file: a new URL never goes with the old URL's key. When the file
        // cannot be saved, the old key is put back.
        let old = self.tokens.get(&account(&id)).await?.map(ApiKey::from);
        self.set_key(&id, key.as_ref()).await?;
        if let Err(error) = self.save(changed).await {
            let _ = self.set_key(&id, old.as_ref()).await;
            return Err(error);
        }
        Ok(())
    }

    async fn remove(&self, id: String) -> Result<()> {
        // Agents reaching their model through it would stop starting: refused, so that the user
        // chooses for them first, rather than their sessions going another way unseen.
        let agents = (self.used_by)(&id);
        if !agents.is_empty() {
            return Err(Error::ProviderInUse { provider: id, agents });
        }
        let _changing = self.changing.lock().await;
        let removed = id.clone();
        let (changed, models_named) = self
            .changed_saying(move |file, before| {
                known(before, &removed)?;
                Ok(file.remove_provider(&removed)?)
            })
            .await?;
        self.bump(&id);
        self.save(changed).await?;
        if models_named {
            // Its models went with it: the briefs follow.
            self.tell_models_changed().await;
        }
        // Nothing is left in the keychain for a provider that is gone.
        self.tokens.remove(&account(&id)).await
    }

    async fn set_model(&self, role: Option<Role>, choice: Option<ModelChoice>) -> Result<()> {
        let _changing = self.changing.lock().await;
        let changed = self
            .changed(move |file, before| {
                if let Some(choice) = &choice {
                    known(before, &choice.provider)?;
                }
                Ok(file.set_model(role, choice.as_ref())?)
            })
            .await?;
        self.save(changed).await?;
        self.tell_models_changed().await;
        Ok(())
    }

    async fn test(&self, id: String) -> Result<ProviderTest> {
        // The provider and its key as one change left them: none is half done.
        let (provider, key, tested_revision) = {
            let _changing = self.changing.lock().await;
            let config = self.config().await?;
            let provider = config
                .provider(&id)
                .cloned()
                .ok_or_else(|| Error::UnknownProvider(id.clone()))?;
            let key = self.key(&id).await?;
            (provider, key, self.revision(&id))
        };
        let test = probe(self.llm.as_ref(), &provider.url, key.as_ref()).await;
        // What it found is recorded, if no change overtook it.
        let _changing = self.changing.lock().await;
        if self.revision(&id) != tested_revision {
            return Ok(test);
        }
        let tested = test.clone();
        self.file(move |path| {
            let mut file = ProvidersFile::open(&path)?;
            let now = file.config()?;
            let Some(current) = now.provider(&id) else {
                return Ok(());
            };
            let forms = tested.recorded(&current.forms);
            // A change by hand to the file is not counted: its URL is checked too.
            if current.url == provider.url && forms != current.forms {
                file.set_forms(&id, &forms)?;
                file.save()?;
            }
            Ok(())
        })
        .await?;
        Ok(test)
    }

    async fn test_new(&self, url: String, key: Option<ApiKey>) -> Result<ProviderTest> {
        let url = gargouille_llm::normalize_url(&url)?;
        Ok(probe(self.llm.as_ref(), &url, given(key).as_ref()).await)
    }

    /// Holds them as a change does, until dropped.
    #[cfg(test)]
    pub(crate) async fn hold(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing.lock().await
    }

    /// `[models]` changed: once this resolves, whoever follows it was told (nobody does once the
    /// engine stopped).
    async fn tell_models_changed(&self) {
        let (told, followed) = oneshot::channel();
        let _ = self.models_changed.send(told);
        let _ = followed.await;
    }
}
