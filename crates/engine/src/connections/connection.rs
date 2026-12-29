//! A connection and a feed while the engine runs them, from the change that began them to the one
//! that ends them: one changed is another, so nothing learned or read through what it was reaches
//! what it is.

use std::sync::{Arc, Mutex, PoisonError};

use gargouille_source::{ConnectionConfig, Connector, FeedConfig, SourceKind};
use tokio::sync::SetOnce;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tokio_util::task::task_tracker::TaskTrackerToken;

use crate::tokens::Tokens;
use crate::{Error, Result};

/// How long a connection or a feed runs: what is done for it is cut when it ends.
#[derive(Debug, Default)]
pub(super) struct Life {
    ended: CancellationToken,
    work: TaskTracker,
}

tokio::task_local! {
    /// The work of the lives what runs now is done in.
    static LIVES: Vec<TaskTracker>;
}

/// The hold of the call to the store being made on the lives it is made in: such a call goes on when
/// who made it is cut, and an end waits until this is dropped. Nothing outside of any. Taken by
/// [`Shared::store`](crate::Shared::store), the one way to the store, so that no read has to think of
/// it; what a life's work spawns is out of it.
pub(crate) fn held() -> Vec<TaskTrackerToken> {
    LIVES
        .try_with(|lives| lives.iter().map(TaskTracker::token).collect())
        .unwrap_or_default()
}

impl Life {
    /// Does `work`, unless it ends first: `None`, `work` dropped where it was.
    pub(super) async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut lives = LIVES.try_with(Clone::clone).unwrap_or_default();
        lives.push(self.work.clone());
        self.work.track_future(self.until_ended(LIVES.scope(lives, work))).await
    }

    /// Waits for `work` until it ends, then not a step further
    /// ([`CancellationToken::run_until_cancelled`] lets it take one more).
    async fn until_ended<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            () = self.ended.cancelled() => None,
            done = work => Some(done),
        }
    }

    /// Ends it: once this resolves, all that ran in it was dropped, its calls to the store done.
    pub(super) async fn end(&self) {
        self.ended.cancel();
        self.work.close();
        self.work.wait().await;
    }
}

/// How a connection connected.
struct Link {
    connector: Arc<dyn Connector>,
    /// For Gargouille's own git (never the agents).
    tokens: Tokens,
}

/// Who the user is on a connection, asked once: kept in memory only, an account name is never
/// written down.
#[derive(Default)]
enum Login {
    #[default]
    Unasked,
    /// It has no account.
    Nobody,
    Is(String),
}

/// A connection the engine runs.
pub(crate) struct Connection {
    /// What it connects with: its hidden views may have changed since.
    config: ConnectionConfig,
    pub(super) life: Life,
    /// How connecting ended, once tried.
    link: SetOnce<std::result::Result<Link, String>>,
    login: Mutex<Login>,
    /// Held by a feed's read from looking at the connection's other feeds until the connection's
    /// state is stored and told: the store and the status say the same.
    pub(crate) state: tokio::sync::Mutex<()>,
}

impl Connection {
    pub(super) fn new(config: ConnectionConfig) -> Self {
        Self {
            config,
            life: Life::default(),
            link: SetOnce::new(),
            login: Mutex::default(),
            state: tokio::sync::Mutex::default(),
        }
    }

    pub(crate) fn id(&self) -> &str {
        &self.config.id
    }

    /// What it connects with.
    pub(crate) fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    /// Reads its `tokens` and connects it as `kind` does.
    pub(super) async fn connect(
        &self,
        kind: Option<&Arc<dyn SourceKind>>,
        tokens: &dyn crate::TokenStore,
    ) -> std::result::Result<Connecting, String> {
        let kind = kind.ok_or_else(|| format!("unknown source kind {:?}", self.config.kind))?;
        let tokens = match self.config.auth {
            gargouille_source::Auth::Token => Tokens::load(tokens, self.id())
                .await
                .map_err(|error| error.to_string())?,
            gargouille_source::Auth::None => Tokens::default(),
        };
        let connector = kind.connect(&self.config, &tokens).map_err(|error| error.to_string())?;
        Ok(Connecting(Link { connector, tokens }))
    }

    /// It was tried: `outcome`, from now on.
    pub(super) fn set(&self, outcome: std::result::Result<Connecting, String>) {
        // Tried once in its life.
        let _ = self.link.set(outcome.map(|Connecting(link)| link));
    }

    /// Waits until it was tried; false when it ended first.
    pub(crate) async fn tried(&self) -> bool {
        self.life.until_ended(self.link.wait()).await.is_some()
    }

    fn link(&self) -> Result<&Link> {
        match self.link.get() {
            Some(Ok(link)) => Ok(link),
            Some(Err(_)) | None => Err(Error::NotConnected(self.id().to_owned())),
        }
    }

    /// What reads it, once connected.
    pub(crate) fn connector(&self) -> Result<Arc<dyn Connector>> {
        Ok(Arc::clone(&self.link()?.connector))
    }

    /// The tokens it connected with, once connected.
    pub(crate) fn tokens(&self) -> Result<&Tokens> {
        Ok(&self.link()?.tokens)
    }

    /// Does `work`, which asks the source or notes what it said, unless the connection ends first:
    /// what the source said of one never bears on the one that takes its place. Never a write the
    /// user asked for: it would be cut.
    pub(crate) async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        self.life.run(work).await
    }

    /// How many works and calls to the store run in it.
    #[cfg(test)]
    pub(crate) fn under_way(&self) -> usize {
        self.life.work.len()
    }

    /// Remembers that the user is `login` on it; whether it is new.
    pub(crate) fn learn(&self, login: &str) -> bool {
        let mut known = self.login.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(&*known, Login::Is(known) if known == login) {
            return false;
        }
        *known = Login::Is(login.to_owned());
        true
    }

    /// It has no account: not asked again.
    pub(crate) fn has_no_login(&self) {
        *self.login.lock().unwrap_or_else(PoisonError::into_inner) = Login::Nobody;
    }

    /// Whether who the user is on it is still to ask.
    pub(crate) fn login_unasked(&self) -> bool {
        matches!(
            *self.login.lock().unwrap_or_else(PoisonError::into_inner),
            Login::Unasked
        )
    }

    /// Who the user is on it, once known.
    pub(crate) fn login(&self) -> Option<String> {
        match &*self.login.lock().unwrap_or_else(PoisonError::into_inner) {
            Login::Is(login) => Some(login.clone()),
            Login::Unasked | Login::Nobody => None,
        }
    }
}

/// What connecting gave, not told yet.
pub(super) struct Connecting(Link);

/// A feed the engine reads.
pub(crate) struct Feed {
    pub(crate) config: FeedConfig,
    /// What it is read through.
    pub(crate) connection: Arc<Connection>,
    pub(super) life: Life,
}

impl Feed {
    pub(super) fn new(config: FeedConfig, connection: Arc<Connection>) -> Self {
        Self {
            config,
            connection,
            life: Life::default(),
        }
    }

    /// Reads it with `read`, unless it ends first.
    pub(crate) async fn run<T>(&self, read: impl Future<Output = T>) -> Option<T> {
        self.life.run(read).await
    }
}
