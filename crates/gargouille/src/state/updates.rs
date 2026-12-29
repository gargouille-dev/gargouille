//! How this copy gets its new versions, for every window: by itself ([`UpdateState`], following
//! `settings.toml`'s `[updates]`), or not (docs/updates.md).

use gargouille_update::{Blocked, UpdateState, Updates};
use gpui_kit::{App, AppContext as _, Entity, Global, Subscription};

use crate::config::shared_settings::SharedSettings;

/// How this copy gets its new versions.
#[derive(Debug, Clone)]
pub enum Updating {
    /// It updates itself: where that stands.
    Itself(Entity<UpdateState>),
    /// It would, but can't be replaced where it is.
    Blocked(Blocked),
    /// A package manager does: the command that does it now.
    Command(&'static str),
    /// Nobody does.
    Nobody,
}

/// The app's [`Updating`], and what follows the setting.
struct Installed {
    updating: Updating,
    _follows_settings: Option<Subscription>,
}

impl Global for Installed {}

impl Updating {
    /// This copy is updated as `updates` says from now on: by itself, it looks for newer versions
    /// now, and while `settings` have it do so.
    pub(crate) fn install(updates: &Updates, settings: &Entity<SharedSettings>, cx: &mut App) {
        let (updating, follows_settings) = match updates {
            Updates::Itself(by) => {
                let state = cx.new(|_| UpdateState::new(by.clone()));
                follow(&state, settings, cx);
                let following = cx.observe(settings, {
                    let state = state.clone();
                    move |settings, cx| follow(&state, &settings, cx)
                });
                (Self::Itself(state), Some(following))
            }
            Updates::Blocked(why) => (Self::Blocked(*why), None),
            Updates::Command(command) => (Self::Command(command), None),
            Updates::Nobody => (Self::Nobody, None),
        };
        cx.set_global(Installed {
            updating,
            _follows_settings: follows_settings,
        });
    }

    /// How this copy gets its new versions; nobody updates it before the app runs.
    #[must_use]
    pub fn global(cx: &App) -> Self {
        cx.try_global::<Installed>()
            .map_or(Self::Nobody, |installed| installed.updating.clone())
    }
}

/// `state` looks for newer versions by itself, or not, as `settings` say.
fn follow(state: &Entity<UpdateState>, settings: &Entity<SharedSettings>, cx: &mut App) {
    let automatic = settings.read(cx).settings().automatic_updates.0;
    state.update(cx, |state, cx| state.look(automatic, cx));
}
