//! A setting: what a page shows as a row, a group or a field of its own, and the search finds.
//!
//! Each page has a list of its settings, made of the constants its rows are drawn from: a row and
//! what the search says of it are one thing.

use gargouille_ui::{Found, FoundState, Item, ItemSize};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, SharedString};

use crate::text;

/// A setting of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Setting {
    /// The id of what shows it, unique in its page.
    pub(super) id: &'static str,
    /// Its title, a key of the translations.
    title: &'static str,
    /// Other words that find it, a key of the translations: "font" for the text size.
    words: &'static str,
}

impl Setting {
    /// The setting shown by `id`, called `title`, found by `words` too.
    pub(super) const fn new(id: &'static str, title: &'static str, words: &'static str) -> Self {
        Self { id, title, words }
    }

    /// What it is called.
    pub(super) fn title(self) -> SharedString {
        text(self.title)
    }

    /// The other words that find it.
    pub(super) fn words(self) -> SharedString {
        text(self.words)
    }

    /// Its row in its page, with its title: tinted and in sight while `found` says it is the one
    /// found.
    pub(super) fn row(self, found: &Entity<FoundState>) -> Item {
        Item::new(self.id)
            .size(ItemSize::Sm)
            .title(self.title())
            .found(found, self.id)
    }

    /// What shows it when it is not a row: a group, a field.
    pub(super) fn part(self, found: &Entity<FoundState>, shown: impl IntoElement) -> Found {
        Found::new(found, self.id).child(shown)
    }
}
