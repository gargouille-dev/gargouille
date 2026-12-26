//! The app's item directory and reference resolver: what `gargouille-ui`'s live items (chips in
//! Markdown, references in questions and tool output, `@` suggestions in the composer) read,
//! fed by the engine through the bridge ([`LiveItems`]).
//!
//! [`install`] sets both globals when an engine starts, and takes them away before the next one
//! (or when none starts): they hold the engine, which stops only once nothing holds it.

use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::{ItemKey, ItemLink};
use gargouille_ui::Menu;
use gargouille_ui::live::{Directory, ItemDirectory, ItemSnapshot, References};
use gpui_kit::{AnyWindowHandle, App, Entity, WeakEntity, Window};

use crate::common::links::web_url;
use crate::parts::item_menu::{ActiveConversation, ItemMenu};
use crate::shell::{Destination, Shell};
use crate::state::LiveItems;

/// The items of the app's engine: one entity each, made by the bridge ([`LiveItems`]); a click
/// shows one in the tab's margin when it lists it, else in its own tab; its menu is the inbox
/// row's ("Open" its tab).
pub struct AppDirectory {
    live: Rc<LiveItems>,
    engine: Arc<Engine>,
    shell: WeakEntity<Shell>,
}

impl std::fmt::Debug for AppDirectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppDirectory")
            .field("live", &self.live)
            .finish_non_exhaustive()
    }
}

impl AppDirectory {
    /// The items of `live`, shown in `shell`'s margin or tabs.
    #[must_use]
    pub fn new(live: Rc<LiveItems>, engine: Arc<Engine>, shell: WeakEntity<Shell>) -> Self {
        Self { live, engine, shell }
    }
}

/// Item `key`, at what the `link` naming it points at when one does.
fn destination(key: &ItemKey, link: Option<&ItemLink>) -> Destination {
    link.map_or_else(|| key.clone().into(), |link| link.clone().into())
}

impl ItemDirectory for AppDirectory {
    /// Only looks up: the bridge made the entity when it read the item (no entity is made
    /// while drawing); an item the inbox does not hold is `None`.
    fn item(&self, key: &ItemKey, _cx: &mut App) -> Option<Entity<ItemSnapshot>> {
        self.live.item(key)
    }

    /// A click on the item where it is named: shown in the active tab's margin when it lists it,
    /// otherwise in its tab ([`Shell::show_item`]), at what its link points at in it; in its review
    /// when that is on the code.
    fn open(&self, key: &ItemKey, link: Option<&ItemLink>, window: &mut Window, cx: &mut App) {
        let to = destination(key, link);
        let _ = self.shell.update(cx, |shell, cx| shell.show_item(to, window, cx));
    }

    /// Its menu wherever it is named: "Open" (its own tab, [`Shell::open_item_tab`]) always, the
    /// inbox's moves when the inbox holds it (one only linked, or a view's, is in none), as a
    /// margin's row has it. Named by a link, that link is what is opened, copied and opened in the
    /// browser, never the item's page instead.
    fn menu(&self, key: &ItemKey, link: Option<&ItemLink>, window: &mut Window, cx: &mut App) -> Menu {
        let (shell, to) = (self.shell.clone(), destination(key, link));
        let url = match link {
            Some(link) => web_url(&link.url),
            None => self.live.web_url(key),
        };
        ItemMenu::new(&self.engine, key.clone(), move |window, cx| {
            let to = to.clone();
            let _ = shell.update(cx, |shell, cx| shell.open_item_tab(to, window, cx));
        })
        .place(
            self.live.place(key).map(|(group, _)| group),
            self.live.place(key).is_some_and(|(_, done)| done),
            self.live.agent_sorted(),
        )
        .url(url)
        .build(window, cx)
    }

    fn suggest(&self, query: &str, _cx: &mut App) -> Vec<ItemKey> {
        self.live.suggest(query)
    }
}

/// The frame that shows the items of an engine.
#[derive(Debug)]
pub struct Frame {
    /// The items, its bridge's.
    pub live: Rc<LiveItems>,
    /// The engine it runs on.
    pub engine: Arc<Engine>,
    /// The frame.
    pub shell: WeakEntity<Shell>,
    /// The window it is in.
    pub window: AnyWindowHandle,
}

/// Sets the `live` globals on the engine `running` runs on, or takes them away (`None`: no engine
/// runs).
pub fn install(running: Option<Frame>, cx: &mut App) {
    if let Some(Frame {
        live,
        engine,
        shell,
        window,
    }) = running
    {
        let front = shell.clone();
        ActiveConversation::answered_by(
            Some(Box::new(move |asking, cx| {
                // Another window's menus are about none of this frame's conversations.
                (asking.window_handle() == window)
                    .then(|| front.upgrade()?.read(cx).active_conversation(cx))
                    .flatten()
            })),
            cx,
        );
        cx.set_global(Directory(Rc::new(AppDirectory::new(Rc::clone(&live), engine, shell))));
        cx.set_global(References(live));
        return;
    }
    ActiveConversation::answered_by(None, cx);
    if cx.has_global::<Directory>() {
        cx.remove_global::<Directory>();
    }
    if cx.has_global::<References>() {
        cx.remove_global::<References>();
    }
}
