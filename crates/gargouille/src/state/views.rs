//! The views, kept current by the bridge: the list the Views place shows, with counts
//! ([`ViewList`]), and each open view's items ([`ViewModel`]), read again in the change batch
//! that touches the inbox, as the inbox's own rows are.

use gargouille_engine::{BoardCard, Engine, InboxRow, ViewId, ViewInfo, ViewRow};
use gargouille_model::{Revision, Timestamp};
use gpui_kit::{Context, SharedString};

use super::Row;
use super::read_at::ReadAt;

/// The views, as the Views place lists them.
#[derive(Debug, Default)]
pub struct ViewList {
    views: Vec<ViewInfo>,
    loaded: bool,
}

impl ViewList {
    /// The views, in order: the built-in ones, then each board feed's.
    #[must_use]
    pub fn views(&self) -> &[ViewInfo] {
        &self.views
    }

    /// View `id`, when it is one.
    #[must_use]
    pub fn get(&self, id: &ViewId) -> Option<&ViewInfo> {
        self.views.iter().find(|view| &view.id == id)
    }

    /// Whether it was read once.
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub(super) fn set(&mut self, views: Vec<ViewInfo>, cx: &mut Context<Self>) {
        self.loaded = true;
        if self.views != views {
            self.views = views;
            cx.notify();
        }
    }
}

/// An item of a view, ready to draw: strings converted once, here, not in `render`.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewItem {
    /// The item as a list row shows it.
    pub row: Row,
    /// Why it is here, as the texts name it: what its reviews say, or why its feeds brought it
    /// (the strongest reason).
    pub why: Option<&'static str>,
    /// Its labels, with their colours as the source writes them.
    pub labels: Vec<(SharedString, Option<String>)>,
    /// Its card, in a board's view.
    pub card: Option<BoardCard>,
    /// What the engine knows of it, which the filter field's search matches.
    pub facts: InboxRow,
}

impl ViewItem {
    pub(super) fn new(engine: &Engine, row: &ViewRow, now: Timestamp) -> Self {
        let item = &row.row.item;
        let shown = Row::from_inbox(engine, &row.row, now);
        Self {
            row: shown,
            why: row.row.why_name(),
            labels: item
                .labels
                .iter()
                .map(|label| (label.name.clone().into(), label.color.clone()))
                .collect(),
            card: row.card.clone(),
            facts: row.row.clone(),
        }
    }
}

/// One open view: what it keeps, in its order. Shared by every tab showing it.
#[derive(Debug)]
pub struct ViewModel {
    id: ViewId,
    items: Vec<ViewItem>,
    loaded: bool,
    error: Option<SharedString>,
    /// The store's revision what it keeps was read at.
    read_at: ReadAt,
}

impl ViewModel {
    pub(super) fn new(id: ViewId) -> Self {
        Self {
            id,
            items: Vec::new(),
            loaded: false,
            error: None,
            read_at: ReadAt::default(),
        }
    }

    /// Which view.
    #[must_use]
    pub fn id(&self) -> &ViewId {
        &self.id
    }

    /// What it keeps, in its order.
    #[must_use]
    pub fn items(&self) -> &[ViewItem] {
        &self.items
    }

    /// Whether it was read once (before that, it is loading, not empty).
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Why it could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Replaces what it keeps (the bridge, and tests).
    pub fn set(&mut self, items: Vec<ViewItem>, cx: &mut Context<Self>) {
        let first = !self.loaded;
        self.loaded = true;
        if first || self.items != items || self.error.is_some() {
            self.items = items;
            self.error = None;
            cx.notify();
        }
    }

    /// Shows what a read `at` answered, or why it could not be read; nothing when what it shows
    /// was read more recently.
    pub(super) fn apply(
        &mut self,
        engine: &Engine,
        at: Revision,
        read: gargouille_engine::Result<Vec<ViewRow>>,
        cx: &mut Context<Self>,
    ) {
        if !self.read_at.take(at) {
            return;
        }
        match read {
            Ok(rows) => {
                let now = Timestamp::now();
                self.set(rows.iter().map(|row| ViewItem::new(engine, row, now)).collect(), cx);
            }
            Err(error) => self.set_error(error.to_string().into(), cx),
        }
    }

    pub(super) fn set_error(&mut self, error: SharedString, cx: &mut Context<Self>) {
        self.loaded = true;
        self.error = Some(error);
        cx.notify();
    }
}
