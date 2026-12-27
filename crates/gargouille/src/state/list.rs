//! The lists of items: a row ready to draw, and a list kept current, the inbox's or a search's.

use std::path::Path;
use std::sync::Arc;

use gargouille_engine::{BriefGroup, Engine, InboxList, InboxQuery, InboxRow};
use gargouille_model::{Care, ItemKey, ItemState, ItemType, Revision, Timestamp};
use gargouille_ui::Tone;
use gpui_kit::{App, Context, SharedString};

use super::facts;
use super::live::LiveItems;
use super::read_at::ReadAt;
use crate::common::links::web_url;
use crate::common::words::{full_time, short_time};
use crate::config::ui_state::BriefsOffDismissed;

/// One row of a list, ready to draw: strings converted once, here, not in `render`.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The item.
    pub key: ItemKey,
    /// Its title.
    pub title: SharedString,
    /// Pull request, issue, ticket…
    pub item_type: ItemType,
    /// Open, merged…
    pub state: ItemState,
    /// Whether it needs the user.
    pub care: Care,
    /// Where it is: `acme/widget#12`.
    pub reference: SharedString,
    /// Why it is here, in a word and its tone: what its brief's rules found, else what its
    /// reviews or its feeds say.
    pub reason: Option<(SharedString, Tone)>,
    /// Who wrote it.
    pub author: Option<SharedString>,
    /// The local file of their picture, once kept: their initials until then.
    pub author_picture: Option<Arc<Path>>,
    /// What the model wrote of it, in a line.
    pub brief: Option<SharedString>,
    /// When it last changed: short, and in full.
    pub time: (SharedString, SharedString),
    /// Where its brief puts it.
    pub group: Option<BriefGroup>,
    /// The user moved it by hand, and their verdict holds.
    pub moved: bool,
    /// Marked done.
    pub done: bool,
    /// Its page on the web, when it has one.
    pub url: Option<SharedString>,
}

impl Row {
    /// The rows of `list`, their times said as seen now.
    fn all(engine: &Engine, list: &InboxList) -> Vec<Self> {
        let now = Timestamp::now();
        list.rows.iter().map(|row| Self::from_inbox(engine, row, now)).collect()
    }

    /// `row` as a list shows it, its time said as seen at `now`.
    pub(super) fn from_inbox(engine: &Engine, row: &InboxRow, now: Timestamp) -> Self {
        let item = &row.item;
        Self {
            brief: row
                .brief
                .as_ref()
                .and_then(|brief| brief.written.as_ref())
                .map(|written| SharedString::from(written.title.clone())),
            reason: facts::reason(row),
            author: item.author.clone().map(SharedString::from),
            author_picture: row.author_picture.as_deref().map(Arc::from),
            time: (short_time(item.updated_at, now), full_time(item.updated_at)),
            group: row.brief.as_ref().and_then(|brief| brief.group),
            moved: row.moved,
            key: item.key.clone(),
            title: item.title.clone().into(),
            item_type: item.item_type,
            state: item.state,
            care: row.care,
            reference: engine.reference(&item.key).into(),
            done: row.done,
            url: web_url(&item.url),
        }
    }
}

/// Whether the notice that briefs are off shows, the inbox's hint and an item page's card alike:
/// no model briefs the items, as `inbox` (the whole inbox) read it, and the user did not dismiss
/// it. The one rule for both.
#[must_use]
pub fn briefs_off_shown(inbox: &LiveQuery, cx: &App) -> bool {
    inbox.rules_only() && !BriefsOffDismissed::get(cx)
}

/// A list kept current: the inbox, and the inbox searched. Views observe it.
#[derive(Debug)]
pub struct LiveQuery {
    query: InboxQuery,
    rows: Vec<Row>,
    loaded: bool,
    /// A model briefs the items: the inbox is sorted by the agent.
    agent_sorted: bool,
    /// How many items it does not list yet: the agent is sorting them (#583).
    sorting: usize,
    read_at: ReadAt,
}

impl LiveQuery {
    /// Keeps what `query` says, not read yet; sorted by the agent when `agent_sorted`.
    pub(super) fn new(query: InboxQuery, agent_sorted: bool) -> Self {
        Self {
            query,
            rows: Vec::new(),
            loaded: false,
            agent_sorted,
            sorting: 0,
            read_at: ReadAt::default(),
        }
    }

    /// Shows `list`, read `at`, unless what it shows was read more recently.
    pub(super) fn apply(&mut self, engine: &Engine, at: Revision, list: &InboxList, cx: &mut Context<Self>) {
        if self.read_at.take(at) {
            self.set(Row::all(engine, list), cx);
        }
    }

    /// Shows the whole inbox, `list`, read `at`, unless what it shows was read more recently; the
    /// items in text (`live`) change in the frame their rows do. `true` when items were learned or
    /// forgotten there ([`LiveItems::set_rows`]).
    pub(super) fn apply_inbox(
        &mut self,
        engine: &Engine,
        at: Revision,
        list: &InboxList,
        live: &LiveItems,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.read_at.take(at) {
            return false;
        }
        self.set_agent_sorted(list.briefs_on, cx);
        self.set_sorting(list.sorting, cx);
        let rows = Row::all(engine, list);
        let references = live.set_rows(&rows, self.agent_sorted, cx);
        self.set(rows, cx);
        references
    }

    /// What it keeps.
    #[must_use]
    pub fn query(&self) -> &InboxQuery {
        &self.query
    }

    /// Its rows, in order.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Whether it was read once (before that, it is loading, not empty).
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether a model briefs the items: the inbox is sorted by the agent.
    #[must_use]
    pub fn agent_sorted(&self) -> bool {
        self.agent_sorted
    }

    /// Whether no model briefs the items, as read: sorted by the rules only. `false` until the
    /// list was read once: not known yet.
    #[must_use]
    pub fn rules_only(&self) -> bool {
        self.loaded && !self.agent_sorted
    }

    /// How many items it does not list yet, the agent sorting them: each is listed once its brief
    /// places it ([`gargouille_engine::InboxList::sorting`]).
    #[must_use]
    pub fn sorting(&self) -> usize {
        self.sorting
    }

    /// Says how many items the agent is sorting (the bridge, and tests).
    pub fn set_sorting(&mut self, sorting: usize, cx: &mut Context<Self>) {
        if self.sorting != sorting {
            self.sorting = sorting;
            cx.notify();
        }
    }

    /// Says whether a model briefs the items (the bridge, and tests).
    pub fn set_agent_sorted(&mut self, sorted: bool, cx: &mut Context<Self>) {
        if self.agent_sorted != sorted {
            self.agent_sorted = sorted;
            cx.notify();
        }
    }

    /// Replaces its rows (the bridge, and tests).
    pub fn set(&mut self, rows: Vec<Row>, cx: &mut Context<Self>) {
        // Read the first time, it says so even with no rows: it is empty, not loading.
        let first = !std::mem::replace(&mut self.loaded, true);
        if first || self.rows != rows {
            self.rows = rows;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inbox_row(brief: Option<gargouille_engine::ItemBrief>) -> InboxRow {
        use gargouille_model::{Item, Reason};
        InboxRow {
            item: Item {
                key: ItemKey::change("fake", "example.com", "acme/widget", 1),
                connection: "fake".into(),
                item_type: ItemType::PullRequest,
                title: "Change".into(),
                state: ItemState::Open,
                url: "https://example.com/acme/widget/pull/1".into(),
                author: None,
                author_is_bot: false,
                created_at: None,
                updated_at: Timestamp(1),
                labels: Vec::new(),
                stack: None,
                ext: None,
                author_avatar: None,
            },
            care: Care::NeedsMe,
            reason: Some(Reason::ReviewRequested),
            why: None,
            reasons: vec![Reason::ReviewRequested],
            unread: false,
            done: false,
            feeds: Vec::new(),
            by_me: false,
            moved: false,
            brief,
            author_picture: None,
        }
    }

    #[test]
    fn a_rows_reason_is_its_rules_word_else_its_feeds_and_its_line_what_the_model_wrote() {
        use gargouille_engine::{BriefRule, BriefText, ItemBrief};

        let brief = |rule, written: Option<&str>| ItemBrief {
            id: 1,
            rule,
            group: None,
            actions: Vec::new(),
            written: written.map(|title| BriefText {
                title: title.into(),
                body: String::new(),
                why: String::new(),
                model: "m".into(),
            }),
            at: Timestamp(1),
        };
        let said = |row: &InboxRow| {
            let (reason, tone) = facts::reason(row).unwrap();
            let line = row
                .brief
                .as_ref()
                .and_then(|brief| brief.written.as_ref())
                .map(|written| written.title.clone());
            (reason.to_string(), tone, line)
        };
        assert_eq!(said(&inbox_row(None)), ("review requested".into(), Tone::Info, None));
        assert_eq!(
            said(&inbox_row(Some(brief(Some(BriefRule::ApprovalReset), None)))),
            ("re-review".into(), Tone::Warning, None)
        );
        assert_eq!(
            said(&inbox_row(Some(brief(
                Some(BriefRule::ChecksFailed),
                Some("Approve again: one tag moved")
            )))),
            (
                "CI failed".into(),
                Tone::Danger,
                Some("Approve again: one tag moved".into())
            )
        );
        for rule in BriefRule::ALL {
            let key = format!("reason.rule.{}", rule.as_str());
            assert_ne!(crate::text(&key).as_ref(), key, "no text for {key}");
        }
        for reason in gargouille_model::Reason::ALL {
            let key = format!("reason.{}", reason.as_str());
            assert_ne!(crate::text(&key).as_ref(), key, "no text for {key}");
        }
    }

    #[test]
    fn what_reviews_say_has_its_words() {
        use gargouille_engine::Why;

        for why in [
            Why::ReviewRequested,
            Why::ReviewNoLongerPending,
            Why::WaitingOnReviewers,
            Why::ApprovalReset,
        ] {
            for key in [
                format!("reason.{}", why.as_str()),
                format!("views.reason.{}", why.as_str()),
            ] {
                assert_ne!(crate::text(&key).as_ref(), key, "no text for {key}");
            }
        }
        // A missing text is its key: what the loop above looks for.
        assert_eq!(crate::text("reason.nope").as_ref(), "reason.nope");
    }
}
