//! What the engine asks of any place a session runs: a folder of this machine, a container, a
//! microVM, a pod. It holds the abstraction alone, and knows no provider.
//!
//! - A [`SandboxProvider`] makes sandboxes, finds them again, stops and destroys them.
//! - A [`Sandbox`] is one session's place: commands run there ([`Sandbox::exec`]), and its files
//!   are read and written.
//! - A [`Process`] is a command running there: its three streams and its end. An agent speaking ACP
//!   on its standard streams needs nothing more, wherever it runs.
//!
//! **What a session may use is said as intent** ([`Forge`]): these repositories, to read or to write.
//! Each provider translates it into its own rules. A token is given to a provider that keeps it from
//! what runs in the sandbox ([`Capabilities::keeps_secrets`]), and to no other.
//!
//! **What a provider can't do is said** ([`Capabilities`]), never pretended: asked for it all the
//! same, it answers [`Error::Unsupported`]. The engine reads the capabilities, never a provider's
//! name.
//!
//! With the feature `test-support`: `conformance`, the suite every provider passes, and `fake`, a
//! provider in memory.

#[cfg(feature = "test-support")]
pub mod conformance;
#[cfg(feature = "test-support")]
pub mod fake;
mod forge;
mod process;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;

pub use forge::{Access, Forge, ForgeKind, Repository, Secret};
pub use process::{Command, Exit, GRACE, Input, Output, Process, Running};

/// Makes sandboxes of one kind, and looks after them. Its methods may be called at once, from any
/// task.
pub trait SandboxProvider: Send + Sync + std::fmt::Debug {
    /// What it can do.
    fn capabilities(&self) -> Capabilities;

    /// Whether `program` would be found in a sandbox made with the provider's defaults, as far as
    /// it knows without making one: `true` when it cannot tell, [`Sandbox::exec`] then says.
    fn finds(&self, program: &str) -> bool;

    /// Makes a sandbox as `spec` asks, running and ready for [`Sandbox::exec`].
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when it can't make one so; nothing is left of one that fails.
    fn create<'a>(&'a self, spec: &'a SandboxSpec) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>>;

    /// Sandbox `id`, made before, by another run of Gargouille maybe. A stopped one is found, and
    /// left so ([`start`](Self::start)).
    ///
    /// # Errors
    ///
    /// [`Error::Gone`] when there is none any more.
    fn attach<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<Arc<dyn Sandbox>>>;

    /// The sandboxes made with all of `labels` ([`SandboxSpec::labels`]), stopped ones too; none
    /// from a provider that does not keep them ([`Capabilities::listed`]).
    fn list<'a>(&'a self, labels: &'a Labels) -> BoxFuture<'a, Result<Vec<SandboxId>>>;

    /// Stops sandbox `id`, its workspace kept: what runs in it ends. Stopped already: nothing to
    /// do.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Capabilities::stops`]; [`Error::Gone`] when there is none
    /// any more.
    fn stop<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>>;

    /// Starts sandbox `id` again after a [`stop`](Self::stop), its workspace as it was. Running:
    /// nothing to do.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Capabilities::stops`]; [`Error::Gone`] when there is none
    /// any more.
    fn start<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>>;

    /// Destroys sandbox `id` with what it was made: a workspace of its own, never a folder it was
    /// given ([`SandboxSpec::folder`]). Gone already: nothing to do. The caller ended what it ran
    /// there.
    fn destroy<'a>(&'a self, id: &'a SandboxId) -> BoxFuture<'a, Result<()>>;

    /// Gives the sandboxes made with the secret `name` ([`Secret::name`]) its new `value`, or takes it
    /// from them: `None`. What runs there goes on with the placeholder it has. Nothing to do when none
    /// was.
    fn renew<'a>(&'a self, name: &'a str, value: Option<&'a str>) -> BoxFuture<'a, Result<()>>;
}

/// One session's place. Stopped ([`SandboxProvider::stop`]), it runs nothing, and its files are not
/// read nor written: [`Error::Stopped`], until it is started again. Destroyed: [`Error::Gone`].
pub trait Sandbox: Send + Sync + std::fmt::Debug {
    /// What finds it again ([`SandboxProvider::attach`]).
    fn id(&self) -> &SandboxId;

    /// Its workspace: absolute, as seen from inside it.
    fn workdir(&self) -> &Path;

    /// Starts `command` in it.
    ///
    /// # Errors
    ///
    /// [`Error::NoProgram`] when its program is not found there.
    fn exec(&self, command: Command) -> BoxFuture<'_, Result<Process>>;

    /// The content of the file at `path`, `limit` bytes at most. A relative path is the
    /// workspace's.
    ///
    /// # Errors
    ///
    /// [`Error::TooLarge`] beyond `limit`, nothing of it kept; [`Error::File`] when it can't be
    /// read.
    fn read<'a>(&'a self, path: &'a Path, limit: u64) -> BoxFuture<'a, Result<Vec<u8>>>;

    /// Writes `content` as the file at `path`, over one already there, the folders above it made.
    /// A relative path is the workspace's. Given up midway, the file may hold a part of it.
    ///
    /// # Errors
    ///
    /// [`Error::File`] when it can't be written.
    fn write<'a>(&'a self, path: &'a Path, content: &'a [u8]) -> BoxFuture<'a, Result<()>>;
}

/// What finds a sandbox again, as its provider names it: kept by the engine, never read by it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SandboxId(String);

impl SandboxId {
    /// The provider's name for it.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The provider's name for it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SandboxId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a sandbox is told apart by among the provider's: its engine, its session. A name or a value
/// is made of ASCII letters, digits, `-`, `_` and `.`, a letter or a digit at both ends, 63 at
/// most: what every provider takes.
pub type Labels = BTreeMap<String, String>;

/// What a new sandbox is to be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxSpec {
    /// What it is made from, by a name the provider resolves (an image, its resources); `None`:
    /// the provider's default, if it has one.
    pub template: Option<String>,
    /// The folder of this machine it works in, there already, absolute, for a provider that works in them
    /// ([`Capabilities::folders`]); `None`: a new, empty workspace of its own.
    pub folder: Option<PathBuf>,
    /// What finds it again among the provider's ([`SandboxProvider::list`]).
    pub labels: Labels,
    /// The repositories it may use, by forge, for a provider that keeps their tokens
    /// ([`Capabilities::keeps_secrets`]).
    pub forges: Vec<Forge>,
}

impl SandboxSpec {
    /// One working in `folder`, a folder of this machine.
    #[must_use]
    pub fn in_folder(folder: PathBuf) -> Self {
        Self {
            folder: Some(folder),
            ..Self::default()
        }
    }
}

/// What a provider can do: the engine does without the rest, or says why it can't.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each is a question of its own")]
pub struct Capabilities {
    /// Its sandboxes work in folders of this machine ([`SandboxSpec::folder`]). Otherwise each has
    /// a workspace of its own.
    pub folders: bool,
    /// It keeps its sandboxes and their labels: another run of Gargouille lists them
    /// ([`SandboxProvider::list`]).
    pub listed: bool,
    /// A sandbox may be stopped, its workspace kept, and started again
    /// ([`SandboxProvider::stop`]).
    pub stops: bool,
    /// What a sandbox reaches is limited to what its session was given. Otherwise what runs in it
    /// may send anything anywhere, and the user is told so.
    pub egress_enforced: bool,
    /// It keeps the secrets a sandbox uses ([`SandboxSpec::forges`]) from what runs there, which sees
    /// placeholders. Otherwise it is given none: it refuses a sandbox that needs one.
    pub keeps_secrets: bool,
}

/// What can go wrong, in no provider's terms.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The provider can't do this ([`Capabilities`] says).
    #[error("this kind of sandbox can't {0}")]
    Unsupported(&'static str),
    /// There is no such sandbox any more.
    #[error("sandbox {0} is gone")]
    Gone(SandboxId),
    /// The sandbox is stopped: it is to be started first.
    #[error("sandbox {0} is stopped")]
    Stopped(SandboxId),
    /// The command's program is not in the sandbox.
    #[error("{0} is not found")]
    NoProgram(String),
    /// The file holds more than was to be read.
    #[error("{} holds more than {limit} bytes", .path.display())]
    TooLarge {
        /// The file.
        path: PathBuf,
        /// The most to be read, in bytes.
        limit: u64,
    },
    /// A file can't be read or written.
    #[error("{}: {error}", .path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// Why.
        error: std::io::Error,
    },
    /// The provider failed: what it said, for the user. Never a secret.
    #[error("{0}")]
    Failed(String),
}

/// A sandbox's result.
pub type Result<T> = std::result::Result<T, Error>;
