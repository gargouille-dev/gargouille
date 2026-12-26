//! The settings searched: the pages and the settings whose name, or other words, hold a text, as
//! rows of the tree. Never the values: a secret or a command is not found.

use gargouille_ui::TreeRow;
use gpui_kit::{App, SharedString};

use super::matching::{Match, Query, Rank};
use super::navigation::Branch;
use super::{SettingsPage, Stores, navigation};

/// What a search finds.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Results {
    /// The tree's rows: the pages found, the settings found under their page, and what they are
    /// under.
    pub(super) rows: Vec<TreeRow>,
    /// The row of the best match, the first of those as good; none when nothing is found.
    pub(super) best: Option<SharedString>,
}

impl Stores {
    /// What `query` finds.
    pub(super) fn search(&self, query: &Query, cx: &App) -> Results {
        let mut search = Search {
            stores: self,
            query,
            best: None,
            cx,
        };
        let rows = self
            .pages(cx)
            .iter()
            .filter_map(|branch| search.branch(branch))
            .collect();
        Results {
            rows,
            best: search.best.map(|(_, row)| row),
        }
    }
}

/// A search under way, over the tree from top to bottom.
struct Search<'a> {
    stores: &'a Stores,
    query: &'a Query,
    /// The best match so far, and its row.
    best: Option<(Rank, SharedString)>,
    cx: &'a App,
}

impl Search<'_> {
    /// The row of `branch` with what is found under it; none when neither it nor any of that is.
    fn branch(&mut self, branch: &Branch) -> Option<TreeRow> {
        let page = &branch.page;
        let found = self.query.find(&self.stores.page_name(page, self.cx), "");
        self.keep(found.as_ref(), || page.row());
        let mut under: Vec<TreeRow> = self.settings_of(page);
        under.extend(branch.under.iter().filter_map(|branch| self.branch(branch)));
        if found.is_none() && under.is_empty() {
            return None;
        }
        let letters = found.map_or_else(Vec::new, |found| found.letters);
        Some(self.stores.row(page, self.cx).matches(letters).children(under))
    }

    /// The rows of the settings of `page` that are found.
    fn settings_of(&mut self, page: &SettingsPage) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        for setting in self.stores.settings_of(page, self.cx) {
            let title = setting.title();
            let Some(found) = self.query.find(&title, &setting.words()) else {
                continue;
            };
            let row = navigation::setting_row(page, setting);
            self.keep(Some(&found), || row.clone());
            rows.push(TreeRow::new(row, title).matches(found.letters));
        }
        rows
    }

    /// Keeps `row` when what was `found` in it is better than all before it.
    fn keep(&mut self, found: Option<&Match>, row: impl FnOnce() -> SharedString) {
        if let Some(found) = found
            && self.best.as_ref().is_none_or(|(best, _)| found.rank < *best)
        {
            self.best = Some((found.rank, row()));
        }
    }
}
