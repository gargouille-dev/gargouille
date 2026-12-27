//! Items as they are now, for every component that shows one.
//!
//! A component showing an item takes its key, never its state: it reads the item's entity from
//! the [`ItemDirectory`] while it draws. gpui redraws every view that read an entity when that
//! entity changes, so a pull request turning draft, merged or closed changes everywhere it is
//! shown, and nowhere else. The app's directory is fed by the engine; the stories use samples.
//!
//! References in text come from one [`References`] resolver, so a description, a comment and a
//! conversation find the same items. Nothing here knows a source by name.

use std::ops::Range;
use std::rc::Rc;

use gargouille_model::{Container, ItemKey, ItemLink, ItemState, ItemType, SourceIdentity};
use gpui_kit::{App, Entity, Global, SharedString, Window};

use crate::{Menu, StackedProgress};

/// What a picture of an item needs: what it is, its state, its title, where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSnapshot {
    /// The item.
    pub key: ItemKey,
    /// What it is.
    pub item_type: ItemType,
    /// Its state now.
    pub state: ItemState,
    /// Its title.
    pub title: SharedString,
    /// How it is written where it is shown: `acme/widget#12`, `KEY-7`.
    pub reference: SharedString,
    /// Its state in words, translated: "Merged".
    pub state_label: SharedString,
    /// Where it comes from.
    pub source: SourceIdentity,
    /// What follows its reference where a text names it, in the user's words, brackets included:
    /// "(stack of 11)". The words of the link that names it, when it has some, take their place.
    pub words: Option<SharedString>,
    /// A line about where it stands, under its title on its card: "into main · 4 merged".
    pub detail: Option<SharedString>,
    /// How far the changes it holds are, under them on its card, for a stack.
    pub progress: Option<StackedProgress>,
}

impl ItemSnapshot {
    /// What it is in one line, for assistive technology: "acme/widget#12, Merged, Fix the
    /// cache".
    #[must_use]
    pub fn summary(&self) -> SharedString {
        self.summary_as(&self.reference)
    }

    /// [`summary`](Self::summary), the item written `reference`: what a link points at in it said
    /// too, "acme/widget#12 (comment), Merged, Fix the cache".
    pub(crate) fn summary_as(&self, reference: &str) -> SharedString {
        format!("{reference}, {}, {}", self.state_label, self.title).into()
    }
}

/// A link to an item, as a text naming it shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownLink {
    /// The item, what the link points at in it, and the link as written.
    pub link: ItemLink,
    /// What it points at, in the user's words, as they follow the item's reference, brackets
    /// included: "(comment)". `None` for the item itself.
    pub words: Option<SharedString>,
}

/// Where components find items: one live entity per item, and what to do with one.
pub trait ItemDirectory {
    /// The entity of `key`, shared by everything showing it; `None` for an item nobody knows.
    fn item(&self, key: &ItemKey, cx: &mut App) -> Option<Entity<ItemSnapshot>>;

    /// Opens `key`: its tab. With the `link` that names it, when one does: what it points at.
    fn open(&self, key: &ItemKey, link: Option<&ItemLink>, window: &mut Window, cx: &mut App);

    /// What can be done with `key`, on right click: the same menu wherever the item is shown,
    /// about the `link` that names it when one does.
    fn menu(&self, key: &ItemKey, link: Option<&ItemLink>, window: &mut Window, cx: &mut App) -> Menu;

    /// The items that match `query` (typed after `@`), the most likely first; none by default.
    fn suggest(&self, query: &str, cx: &mut App) -> Vec<ItemKey> {
        let _ = (query, cx);
        Vec::new()
    }
}

/// The directory in use, set once by the app (or a story).
#[derive(Clone)]
pub struct Directory(pub Rc<dyn ItemDirectory>);

impl Global for Directory {}

impl std::fmt::Debug for Directory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Directory")
    }
}

/// The live snapshot of `key`, read so the caller's view redraws when it changes.
pub fn snapshot(key: &ItemKey, cx: &mut App) -> Option<ItemSnapshot> {
    let directory = cx.try_global::<Directory>()?.0.clone();
    let entity = directory.item(key, cx)?;
    Some(entity.read(cx).clone())
}

/// Whether the directory in use knows `key`, without following its changes.
pub(crate) fn knows(key: &ItemKey, cx: &mut App) -> bool {
    let directory = cx.try_global::<Directory>().map(|directory| directory.0.clone());
    directory.is_some_and(|directory| directory.item(key, cx).is_some())
}

/// Opens `key`, named by `link` when it is one, with the directory in use.
pub fn open(key: &ItemKey, link: Option<&ItemLink>, window: &mut Window, cx: &mut App) {
    if let Some(directory) = cx.try_global::<Directory>().map(|directory| directory.0.clone()) {
        directory.open(key, link, window, cx);
    }
}

/// The right-click menu of `key`, named by `link` when it is one, with the directory in use;
/// empty without one.
pub fn menu(key: &ItemKey, link: Option<&ItemLink>, window: &mut Window, cx: &mut App) -> Menu {
    match cx.try_global::<Directory>().map(|directory| directory.0.clone()) {
        Some(directory) => directory.menu(key, link, window, cx),
        None => Menu::new(),
    }
}

/// The items that match `query`, with the directory in use; none without one.
pub fn suggest(query: &str, cx: &mut App) -> Vec<ItemKey> {
    match cx.try_global::<Directory>().map(|directory| directory.0.clone()) {
        Some(directory) => directory.suggest(query, cx),
        None => Vec::new(),
    }
}

/// Finds the items a text names: the sources' own patterns, behind one resolver.
pub trait ReferenceResolver {
    /// The items `text` names, a bare reference (`#12`) read in `home`, or not at all without
    /// one: byte ranges in order, without overlap, each
    /// with the item it most likely is.
    fn find(&self, text: &str, home: Option<&Container>) -> Vec<(Range<usize>, ItemKey)>;

    /// The item `url`, a whole link, points to, what it points at there and its words; `None` for
    /// anything else, and by default. Asked while a chip draws, so it only reads the link.
    fn link(&self, url: &str) -> Option<ShownLink> {
        let _ = url;
        None
    }

    /// Changes when what it finds may change (a project or a connection added): texts marked
    /// with it are marked again. Constant by default.
    fn revision(&self) -> u64 {
        0
    }
}

/// The resolver in use, set once by the app (or a story).
#[derive(Clone)]
pub struct References(pub Rc<dyn ReferenceResolver>);

impl Global for References {}

impl std::fmt::Debug for References {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("References")
    }
}

/// The revision of the resolver in use; 0 without one.
#[must_use]
pub fn references_revision(cx: &App) -> u64 {
    cx.try_global::<References>()
        .map_or(0, |references| references.0.revision())
}

/// The items `text` names, with the resolver in use; none without one.
#[must_use]
pub fn find_references(text: &str, home: Option<&Container>, cx: &App) -> Vec<(Range<usize>, ItemKey)> {
    cx.try_global::<References>()
        .map_or_else(Vec::new, |references| references.0.find(text, home))
}

/// The item `url` links to, what it points at there and its words, with the resolver in use;
/// `None` when it is no link to an item, and without one.
#[must_use]
pub fn link(url: &str, cx: &App) -> Option<ShownLink> {
    cx.try_global::<References>()
        .and_then(|references| references.0.link(url))
}
