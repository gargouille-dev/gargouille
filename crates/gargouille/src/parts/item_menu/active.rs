//! The conversation the user is in: where an item can be linked, from its menu wherever it is.
//! Each window has its own.

use gargouille_model::ItemKey;
use gargouille_model::agent::SessionKey;
use gpui_kit::{App, Entity, Global, Window};

use crate::state::SessionModel;

/// The session shown in front.
#[derive(Debug, Clone)]
pub struct ActiveConversation {
    /// The session.
    pub key: SessionKey,
    /// Its model: what it links.
    pub model: Entity<SessionModel>,
    /// The items listed by what the conversation is about, not by a link: never linked nor
    /// unlinked.
    pub own: Vec<ItemKey>,
}

/// Tells which conversation is in front in a window, when one is.
pub type InFront = Box<dyn Fn(&Window, &App) -> Option<ActiveConversation>>;

/// Asked each time, never kept: the answer changes with the tabs and with what they show.
struct Asked(InFront);

impl Global for Asked {}

impl ActiveConversation {
    /// Makes `now` what [`ActiveConversation::now`] answers: whoever shows the conversations
    /// knows. `None`: nothing shows any.
    pub fn answered_by(now: Option<InFront>, cx: &mut App) {
        match now {
            Some(now) => cx.set_global(Asked(now)),
            None if cx.has_global::<Asked>() => {
                cx.remove_global::<Asked>();
            }
            None => {}
        }
    }

    /// The conversation the user is in, in `window`, if any.
    #[must_use]
    pub fn now(window: &Window, cx: &App) -> Option<Self> {
        cx.try_global::<Asked>()?.0(window, cx)
    }
}
