//! What the views read, kept current, and what they change: the bridge to the engine and the models
//! it keeps ([`Bridge`]), the engine itself ([`EngineRunner`]), and the stores of what the settings
//! change. None of it knows a window.

mod agents;
mod bridge;
mod changing;
mod clones;
mod connections;
mod engine_runner;
mod errors;
mod facts;
#[cfg(test)]
mod fixture;
mod git;
mod groups;
mod item;
mod list;
mod live;
mod providers;
mod read_at;
mod review;
mod sessions;
pub(crate) mod stacks;
mod updates;
mod views;

pub(crate) use self::agents::{AgentCheck, AgentsStore, Unwritten};
pub(crate) use self::bridge::ConnectionsChanged;
pub use self::bridge::{Ask, Bridge, Interrupt, PER_ROUND, QUIET, SyncStatus};
pub use self::clones::{ChoicesRead, RepositoryChoices};
pub(crate) use self::connections::{AccountCheck, ConnectionsStore, SourcesUntaken, TokenKept};
pub use self::engine_runner::EngineRunner;
pub use self::errors::{explain, explain_git};
pub use self::git::{DiffPair, DiffRead, FileChange};
pub use self::groups::Group;
pub(crate) use self::groups::{GROUPS, move_to, moves};
pub use self::item::ItemModel;
pub use self::list::{LiveQuery, Row, briefs_off_shown};
pub use self::live::{ASK_AGAIN, LiveItems, SUGGESTED};
pub(crate) use self::providers::{ProviderCheck, ProvidersStore, SignInState, SigningIn};
pub use self::review::{ChangesRead, ReviewFiles, ReviewModel};
pub use self::sessions::{
    SessionList, SessionModel, SessionRow, TRANSCRIPT_PAGE, agent_for, background_count, subagent_state,
    title as session_title,
};
pub use self::updates::Updating;
pub use self::views::{ViewItem, ViewList, ViewModel};
