//! An open item, shared by the panels that show it.

use gargouille_engine::ItemView;
use gargouille_model::{ItemKey, Revision};
use gpui_kit::{Context, SharedString};

use super::read_at::ReadAt;

/// An item open in a panel: shared by every panel showing it, kept current by the bridge.
#[derive(Debug)]
pub struct ItemModel {
    key: ItemKey,
    view: Option<ItemView>,
    error: Option<SharedString>,
    /// Its details were read from its source since it was opened, and what they changed applied
    /// (or the read failed): what it shows from then on is what the user saw.
    fresh: bool,
    read_at: ReadAt,
}

impl ItemModel {
    /// The model of `key`, not read yet.
    pub(super) fn new(key: ItemKey) -> Self {
        Self {
            key,
            view: None,
            error: None,
            fresh: false,
            read_at: ReadAt::default(),
        }
    }

    /// The item.
    #[must_use]
    pub fn key(&self) -> &ItemKey {
        &self.key
    }

    /// What the engine knows of it; `None` until read, or when it is gone.
    #[must_use]
    pub fn view(&self) -> Option<&ItemView> {
        self.view.as_ref()
    }

    /// Why its details could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Whether its details were read from its source since it was opened, or could not be:
    /// until then, it shows what was stored.
    #[must_use]
    pub fn fresh(&self) -> bool {
        self.fresh
    }

    /// Shows what a read `at` answered, unless what it shows was read more recently.
    pub(super) fn apply(
        &mut self,
        at: Revision,
        read: gargouille_engine::Result<Option<ItemView>>,
        cx: &mut Context<Self>,
    ) {
        if !self.read_at.take(at) {
            return;
        }
        match read {
            Ok(view) => self.set(view, cx),
            Err(error) => self.set_error(Some(error.to_string().into()), cx),
        }
    }

    fn set(&mut self, view: Option<ItemView>, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            cx.notify();
        }
    }

    pub(super) fn set_error(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        if self.error != error {
            self.error = error;
            cx.notify();
        }
    }

    /// Its details were read from its source, and what they changed is applied; `error` says why
    /// when they could not be read.
    pub(super) fn refreshed(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        self.set_error(error, cx);
        self.fresh = true;
        cx.notify();
    }
}
