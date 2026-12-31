//! What went wrong with an engine call, in words.

use gargouille_engine::{AgentFailure, Error};
use gpui_kit::SharedString;

use crate::text;

/// What went wrong with an engine call, as the user is told.
#[must_use]
pub fn explain(error: &Error) -> SharedString {
    match error {
        Error::Agent(AgentFailure::NotInstalled { command }) => {
            rust_i18n::t!("session.error.not_installed", command = command)
                .into_owned()
                .into()
        }
        Error::Agent(AgentFailure::SignInRequired { .. }) => text("session.error.sign_in"),
        Error::NotRunning(_) => text("session.error.not_running"),
        Error::Prompt(error) => rust_i18n::t!("session.error.prompt", why = error.to_string())
            .into_owned()
            .into(),
        Error::Attachment(error) => rust_i18n::t!("session.error.attachment", why = error.to_string())
            .into_owned()
            .into(),
        // A first message that did not start its session: why.
        Error::Unsent(unsent) => explain(&unsent.error),
        // Where it works, in git.
        error => explain_git(error),
    }
}

/// What went wrong with Gargouille's git, as the user is told: a connection not connected, a
/// repository it does not reach, git's own words.
#[must_use]
pub fn explain_git(error: &Error) -> SharedString {
    match error {
        Error::NotConnected(connection) => rust_i18n::t!("git.error.not_connected", connection = connection)
            .into_owned()
            .into(),
        Error::NoWorktree(_) => text("git.error.no_worktree"),
        Error::GitTooLarge { .. } => text("git.error.too_large"),
        Error::Git(said) => rust_i18n::t!("git.error.git", said = said).into_owned().into(),
        error => error.to_string().into(),
    }
}
