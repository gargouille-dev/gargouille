//! Where the app's files and tokens are, and which sources it knows: what starts the engine, and
//! what the settings change. Tests give their own, on a temporary directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use futures::future::BoxFuture;
use gargouille_engine::{
    AgentsConfig, Connect, Engine, EngineOptions, Fetch, GitOptions, HttpConnect, HttpFetch, SourcesConfig, TokenStore,
};
use gargouille_platform::desktop::{Desktop, SystemDesktop};
use gargouille_platform::{AppIdentity, Install, Keychain, Paths, Programs};
use gargouille_sandbox_host::HostProvider;
use gargouille_source::SourceKind;
use gargouille_update::{AfterQuitting, Updates};

use crate::config::app_settings::AppSettingsFile;

/// Where tokens are kept: read by the engine, written and removed by the settings.
pub trait Vault: TokenStore {
    /// Stores `secret` under `account`.
    fn set(&self, account: String, secret: String) -> BoxFuture<'static, Result<(), String>>;
    /// Removes what is stored under `account` (nothing stored is fine).
    fn delete(&self, account: String) -> BoxFuture<'static, Result<(), String>>;
    /// Whether something is stored under `account`.
    fn has(&self, account: String) -> BoxFuture<'static, Result<bool, String>>;
    /// What is stored under `account`: only when the user asked to see it (an agent's secret
    /// variable shown), dropped once hidden again.
    fn read(&self, account: String) -> BoxFuture<'static, Result<Option<String>, String>>;
}

impl Vault for Keychain {
    fn set(&self, account: String, secret: String) -> BoxFuture<'static, Result<(), String>> {
        let keychain = *self;
        Box::pin(async move { keychain.set(&account, &secret).await.map_err(|error| error.to_string()) })
    }

    fn delete(&self, account: String) -> BoxFuture<'static, Result<(), String>> {
        let keychain = *self;
        Box::pin(async move { keychain.delete(&account).await.map_err(|error| error.to_string()) })
    }

    fn has(&self, account: String) -> BoxFuture<'static, Result<bool, String>> {
        let keychain = *self;
        Box::pin(async move {
            keychain
                .get(&account)
                .await
                .map(|token| token.is_some())
                .map_err(|error| error.to_string())
        })
    }

    fn read(&self, account: String) -> BoxFuture<'static, Result<Option<String>, String>> {
        let keychain = *self;
        Box::pin(async move { keychain.get(&account).await.map_err(|error| error.to_string()) })
    }
}

/// Calls `vault` on a thread of its own and resolves with its answer: a keychain call can block
/// (macOS's and Windows' are synchronous; a prompt waits on the user), and the UI thread never
/// waits on one. The app asks the vault through this only.
pub(crate) async fn off_the_ui<T: Send + 'static>(
    vault: &Arc<dyn Vault>,
    call: impl FnOnce(&dyn Vault) -> BoxFuture<'static, Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    let vault = Arc::clone(vault);
    let asked = async move { call(vault.as_ref()).await };
    crate::common::threads::on_its_thread("keychain", asked).await?
}

/// The app's files, tokens and source kinds.
pub struct Setup {
    /// `sources.toml`.
    pub sources: PathBuf,
    /// `agents.toml`: the user's coding agents, over Gargouille's own.
    pub agents: PathBuf,
    /// `providers.toml`: the LLM providers.
    pub providers: PathBuf,
    /// The database.
    pub database: PathBuf,
    /// `ui.toml`: how the user left the window ([`crate::config::ui_state`]).
    pub ui_state: PathBuf,
    /// `notifications.toml`: what Gargouille tells, and how it runs in the background
    /// ([`crate::config::notifications`]).
    pub notifications: PathBuf,
    /// `settings.toml`: the app's own settings, as where new sessions' folders are made
    /// ([`crate::config::app_settings`]).
    pub settings: PathBuf,
    /// The source kinds this build knows.
    pub kinds: Vec<Arc<dyn SourceKind>>,
    /// Where tokens, and the AI providers' keys, are kept. The app asks it off the UI thread
    /// (on a thread of its own: a keychain call can block).
    pub vault: Arc<dyn Vault>,
    /// How AI providers are reached when tested: HTTP for the user, a fake in tests.
    pub llm: Arc<dyn Connect>,
    /// Where people's pictures are kept: the cache directory's `avatars`.
    pub avatars: PathBuf,
    /// Where the images in the text shown are kept: the cache directory's `images`.
    pub images: PathBuf,
    /// How people's pictures off every connection's host are read (without credentials): HTTP
    /// for the user, a fake in tests.
    pub pictures: Arc<dyn Fetch>,
    /// How often feeds are read, at least.
    pub poll_interval: Duration,
    /// Added to the environment of every git process Gargouille runs (never a token): empty for
    /// the user, the tests' scratch git configuration in tests.
    pub git_environment: Vec<(String, String)>,
    /// Where programs are looked up (a forge's login tool, an agent's command), and the `PATH`
    /// agents start with: the user's login shell's, resolved off the UI thread as the app starts;
    /// fixed in tests, never the user's.
    pub programs: Programs,
    /// The desktop: its tray. The system's for the user, a fake in tests.
    pub desktop: Arc<dyn Desktop>,
    /// How this copy gets its new versions: as it was installed for the user, fixed in tests.
    pub updates: Updates,
    /// What is left to install once the app has quit: `main` does it.
    pub after_quitting: AfterQuitting,
    /// The user's home directory: their own git clones are looked for in its usual folders,
    /// unless `settings.toml` says where
    /// ([`AppSettings::clone_roots`](crate::config::app_settings::AppSettings::clone_roots)). `None` in tests: none
    /// looked for there.
    pub home: Option<PathBuf>,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("sources", &self.sources)
            .field("agents", &self.agents)
            .field("providers", &self.providers)
            .field("database", &self.database)
            .field("ui_state", &self.ui_state)
            .field("notifications", &self.notifications)
            .field("settings", &self.settings)
            .field("kinds", &self.kinds.iter().map(|kind| kind.id()).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Setup {
    /// The user's: `sources.toml`, `agents.toml`, `providers.toml`, `notifications.toml` and
    /// `settings.toml` in the config directory, the database in the data directory,
    /// `ui.toml` in the state directory, tokens in the system keychain; its sources of `kinds`.
    ///
    /// # Errors
    ///
    /// When the home directory cannot be found.
    pub fn detect(kinds: Vec<Arc<dyn SourceKind>>) -> anyhow::Result<Self> {
        let app = AppIdentity::GARGOUILLE;
        let paths = Paths::detect(&app).context("cannot find the home directory")?;
        Ok(Self {
            sources: paths.config().join("sources.toml"),
            agents: paths.config().join("agents.toml"),
            providers: paths.config().join("providers.toml"),
            database: paths.data().join("gargouille.db"),
            ui_state: paths.state().join("ui.toml"),
            notifications: paths.config().join("notifications.toml"),
            settings: paths.config().join("settings.toml"),
            kinds,
            vault: Arc::new(Keychain::new(&app)),
            llm: Arc::new(HttpConnect),
            avatars: paths.cache().join("avatars"),
            images: paths.cache().join("images"),
            pictures: Arc::new(HttpFetch::default()),
            poll_interval: Duration::from_secs(60),
            git_environment: Vec::new(),
            programs: Programs::login_shell(),
            desktop: Arc::new(SystemDesktop),
            updates: updates(Install::detect())?,
            after_quitting: AfterQuitting::default(),
            home: std::env::home_dir(),
        })
    }

    /// Starts an engine on these files. It reads nothing until a window listens
    /// (`Bridge::new`): nothing is told before.
    ///
    /// # Errors
    ///
    /// When the data directory cannot be created, `sources.toml`, `agents.toml` or
    /// `providers.toml` is invalid, or the database cannot be opened.
    pub fn start_engine(&self) -> anyhow::Result<Arc<Engine>> {
        let data = self.data();
        std::fs::create_dir_all(&data).with_context(|| format!("cannot create {}", data.display()))?;
        let tokens: Arc<dyn TokenStore> = Arc::clone(&self.vault) as Arc<dyn TokenStore>;
        let engine = Engine::start(EngineOptions {
            database: self.database.clone(),
            sources: SourcesConfig::load(&self.sources)?,
            agents: AgentsConfig::load(&self.agents)?,
            providers: self.providers.clone(),
            llm: Arc::clone(&self.llm),
            kinds: self.kinds.clone(),
            tokens,
            poll_interval: self.poll_interval,
            git: GitOptions {
                environment: self.git_environment.clone(),
                clone_roots: AppSettingsFile::load(self.settings.clone())
                    .settings()
                    .clone_roots(self.home.as_deref()),
                ..GitOptions::new(data)
            },
            avatars: self.avatars.clone(),
            images: self.images.clone(),
            pictures: Arc::clone(&self.pictures),
            host: Arc::new(HostProvider::new(self.programs.clone())),
        })?;
        Ok(Arc::new(engine))
    }

    /// The data directory: the database's, and Gargouille's clones, sessions' worktrees and new
    /// sessions' folders (unless `settings.toml` puts those elsewhere).
    #[must_use]
    pub fn data(&self) -> PathBuf {
        self.database.parent().map_or_default(Path::to_path_buf)
    }

    /// The kind `id`.
    #[must_use]
    pub fn kind(&self, id: &str) -> Option<&Arc<dyn SourceKind>> {
        self.kinds.iter().find(|kind| kind.id() == id)
    }
}

/// How a copy installed as `install` gets its new versions.
///
/// # Errors
///
/// When the update channel of this build is not one.
#[cfg_attr(
    not(feature = "self-update"),
    allow(clippy::unnecessary_wraps, reason = "only the updater can fail")
)]
fn updates(install: Install) -> anyhow::Result<Updates> {
    if let Some(command) = install.update_command() {
        return Ok(Updates::Command(command));
    }
    #[cfg(feature = "self-update")]
    if install.updates_itself() {
        if let Some(blocked) = blocked() {
            tracing::warn!("Gargouille can't update itself where it is: {blocked:?}");
            return Ok(Updates::Blocked(blocked));
        }
        let updater =
            gargouille_update::PackagerUpdater::new(env!("CARGO_PKG_VERSION"), gargouille_update::Channel::current())?;
        return Ok(Updates::Itself(Arc::new(updater)));
    }
    Ok(Updates::Nobody)
}

/// Why the app can't replace itself, if it can't. On Windows its installer does, per user.
#[cfg(feature = "self-update")]
#[must_use]
pub(crate) fn blocked() -> Option<gargouille_update::Blocked> {
    #[cfg(target_os = "macos")]
    if let Err(error) = gargouille_platform::bundle_replaceable() {
        return Some(match error.kind() {
            std::io::ErrorKind::ReadOnlyFilesystem => gargouille_update::Blocked::ReadOnly,
            _ => gargouille_update::Blocked::NotAllowed,
        });
    }
    None
}
