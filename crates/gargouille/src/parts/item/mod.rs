//! The item panel: an item's header, what can be done with it, and its details as sections,
//! drawn with the design system's item components. It sits in the margin of a tab's page, beside
//! the conversation, under the items linked to it.
//!
//! What can be done is what the item's source offers ([`ItemView::actions`]): each action is
//! performed through the engine (logged) after a click, the outward ones once confirmed; the item
//! is read again after it, and the margin says how it went.

mod actions;
mod events;
mod pointed;
mod sections;

use futures::FutureExt as _;
use gargouille_engine::{BriefOutcome, CommentFold, Engine, Freshness, ItemView, Origin};
use gargouille_model::{Action, ItemKey, ItemState, ItemType, Section, SourceIdentity, Timestamp};
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Alert, AlertDialog, AlertVariant, Brief, Button, ButtonVariant, Checkbox, CommentEditor, CommentEditorEvent,
    CommentEditorState, Dialog, DropdownMenu, Field, Form, IconName, Input, InputState, ItemHeader, ItemMark, Label,
    LabelTag, Link, Menu, MenuItem, Person, StackBody, Textarea, TextareaState, WhatWasWrong, WhatWasWrongLabels,
    open_alert_dialog, open_dialog,
};
use gpui_kit::Focusable as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Hsla, Role, SharedString, Subscription, Task, TestSupportExt as _, Window, div,
};

use crate::common::links::web_url;
use crate::common::words::{short_time, text};
use crate::config::app_settings::DiscussionOrder;
use crate::config::shared_settings::SharedSettings;
use crate::config::ui_state::BriefsOffDismissed;
use crate::parts::item_menu::{browse, copy_link};
use crate::state::{Bridge, ItemModel, LiveQuery, briefs_off_shown, stacks};
use actions::{ActionShown, Place};
pub use events::EventShown;
pub use pointed::OnTheCode;
use sections::{Extras, FactValue, Folds, Part, TimeShown};

/// The user chose an item where it is named, in a list or a conversation, to open in its tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenItem(pub ItemKey);

/// The id of the header's Done (or Not done), and of the palette's command doing the same.
pub(crate) const DONE: &str = "item-done";

/// Item `key`'s mark, as `bridge` knows it: its kind and state (as read, or its key's kind), its
/// source's mark when the engine knows its source.
pub(crate) fn mark_of(
    bridge: &crate::state::Bridge,
    key: &gargouille_model::ItemKey,
    cx: &gpui_kit::App,
) -> gpui_kit::AnyElement {
    use gpui_kit::IntoElement as _;
    let known = bridge.live().item(key).map(|item| {
        let item = item.read(cx);
        (item.item_type, item.state)
    });
    let (item_type, state) = known.unwrap_or_else(|| (key.item_type(), gargouille_model::ItemState::Unknown));
    match bridge.engine().identity(key.kind()) {
        Some(source) => gargouille_ui::ItemMark::new(item_type, state, source).into_any_element(),
        None => gargouille_ui::ItemIcon::new(item_type, state).into_any_element(),
    }
}

/// The items `view` links, each with how it relates ("closes this"), in the source's order.
#[must_use]
pub fn links(view: &ItemView) -> Vec<(gargouille_model::ItemKey, SharedString)> {
    view.sections
        .iter()
        .flatten()
        .filter_map(|section| match section {
            Section::Links(links) => Some(links),
            _ => None,
        })
        .flatten()
        .map(|link| (link.key.clone(), sections::relation_word(link.relation)))
        .collect()
}

/// Whether the comment `id` of the conversation of `view` is on the code; `None` when the
/// conversation does not have it, or was not read yet.
#[must_use]
pub fn is_on_code(view: &ItemView, id: &str) -> Option<bool> {
    let mut sections = view.sections.iter().flatten();
    sections.find_map(|section| match section {
        Section::Discussion(discussion) => discussion
            .comments
            .iter()
            .find(|comment| comment.id == id)
            .map(|comment| comment.on_code),
        _ => None,
    })
}

/// Things to ask about `view` before a conversation starts, as the translation keys of their
/// words: reviewing a change, why its checks fail when one did, what is left, the discussion
/// summed up when there is one.
#[must_use]
pub fn suggestions(view: &ItemView) -> Vec<&'static str> {
    let sections = view.sections.as_deref().unwrap_or_default();
    let change = matches!(view.row.item.item_type, ItemType::PullRequest | ItemType::MergeRequest);
    let failed = sections.iter().any(|section| match section {
        Section::Checks(checks) => checks
            .iter()
            .any(|check| sections::check_state(check.status, check.conclusion) == gargouille_ui::CheckState::Failure),
        _ => false,
    });
    let discussed = sections
        .iter()
        .any(|section| matches!(section, Section::Discussion(discussion) if !discussion.comments.is_empty()));
    [
        (failed, "start.suggest.checks"),
        (change, "start.suggest.review"),
        (true, "start.suggest.left"),
        (discussed, "start.suggest.sum_up"),
    ]
    .into_iter()
    .filter_map(|(shown, key)| shown.then_some(key))
    .collect()
}

/// The order discussions read in, as `settings.toml` says.
fn discussion_order(cx: &gpui_kit::App) -> DiscussionOrder {
    SharedSettings::global(cx).map_or_default(|shared| shared.read(cx).settings().discussion_order)
}

/// How long the details of an item shown stay fresh: shown again, or the window coming forward
/// with it shown, past this, they are read again (#926). Stale ones (the item changed since its
/// details were read) are read at once, whatever their age.
pub const SHOWN_FRESH: std::time::Duration = std::time::Duration::from_mins(1);

/// How long `@` waits for the user to pause before it asks the item's source for people.
const PEOPLE_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

/// `person`, as the comment editor offers them: by their handle when people read it, else by
/// their name; inserted as their source mentions them.
fn mentionable(person: gargouille_source::Person) -> Person {
    let gargouille_source::Person {
        handle,
        shown,
        mention,
        name,
        ..
    } = person;
    match shown {
        Some(shown) => Person::new(shown.clone(), name.unwrap_or(shown)).mention(mention),
        None => Person::named(name.unwrap_or(handle), mention),
    }
}

/// What a dialog asking first draws below its question.
type Drawn = std::rc::Rc<dyn Fn(&gpui_kit::App) -> AnyElement>;
/// What the user wrote in a dialog asking first.
type Written = std::rc::Rc<dyn Fn(&gpui_kit::App) -> String>;

/// What starting a session about an item does.
pub type WorkHandler = std::rc::Rc<dyn Fn(&gargouille_model::ItemKey, &mut Window, &mut gpui_kit::App)>;

/// The source shown when the item's kind is not configured any more: no mark.
const NO_SOURCE: SourceIdentity = SourceIdentity {
    id: "unknown",
    name: "",
    mark: b"<svg xmlns='http://www.w3.org/2000/svg'/>",
    color_light: 0,
    color_dark: 0,
    reactions: &[],
};

/// The colour of a label its source gives none: a neutral grey (a value of the data).
const NO_COLOR: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 0.6,
    a: 1.,
};

/// Where a panel shows its item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Anywhere else: its links as a section; under a margin's row naming it, its header leaves
    /// its reference out ([`ItemPanel::set_named_above`]).
    Alone,
    /// An item tab's own item, in its margin: its links listed above it, not again as a
    /// section; its header always names it, as its tab is about it.
    Own,
}

/// What a panel shows of its item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Shows {
    /// All of it: its head, what can be done with it, its sections.
    #[default]
    Whole,
    /// A view's preview of it, on top of the margin: its head, "Start a session" and "Open",
    /// × closing the preview.
    PreviewHead,
    /// A view's preview of it, under its head: its description and its details.
    PreviewBody,
}

/// A 👎's write ([`ItemPanel::record`]), awaited by what was wrong, which comes after it.
/// The latest 👎: which brief it rated, and its write.
struct DownWritten {
    brief: i64,
    /// Its outcome's id once written; `None` when the write failed.
    outcome: OutcomeWrite,
}

type OutcomeWrite = futures::future::Shared<futures::future::BoxFuture<'static, Option<i64>>>;

/// What a click does in the window: close a preview, open the settings.
type WindowHandler = std::rc::Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>;

/// The panel showing one item. Several panels may show the same [`ItemModel`].
pub struct ItemPanel {
    bridge: Entity<Bridge>,
    model: Entity<ItemModel>,
    /// Where the item comes from, for its mark.
    source: SourceIdentity,
    /// The item, in the words its components take; redone when the model changes.
    shown: Option<Shown>,
    /// A preview's "Start a session".
    on_start: Option<WorkHandler>,
    /// What a click on its reference does: open it in a tab of its own.
    on_reference: Option<WorkHandler>,
    /// Opens the item's review, offered when its source reviews it.
    on_review: Option<WorkHandler>,
    /// Shows one of the changes it holds, when it is a stack.
    on_stacked: Option<WorkHandler>,
    /// The keys of the changes it holds, when it is a stack: their list's one tab stop.
    stacked: gpui_kit::FocusHandle,
    /// Where it shows its item.
    placement: Placement,
    /// A row of the margin's list above it names the item.
    named_above: bool,
    /// What it shows of the item.
    shows: Shows,
    /// What closes it, as a view's preview.
    on_close: Option<WindowHandler>,
    /// Opens the settings where a model for the briefs is chosen, from the card saying they are
    /// off.
    on_brief_settings: Option<WindowHandler>,
    /// Facts its view knows of the item, after its own: why it is there, its board's column.
    view_facts: Vec<(SharedString, SharedString)>,
    /// The write in flight (done, reopen): dropping the panel cancels waiting for it.
    pending: Option<Task<()>>,
    /// What the last write said went wrong.
    error: Option<SharedString>,
    /// Where a comment is written.
    editor: Entity<CommentEditorState>,
    /// The action in flight: one at a time; dropping the panel cancels waiting for it.
    writing: Option<Task<()>>,
    /// What the last action did.
    notice: Option<SharedString>,
    /// Held while it is shown: its running checks are read again.
    watch: Option<gargouille_engine::DetailsWatch>,
    /// While it is shown, redraws it every second a check runs: how long it has run.
    ticking: Option<Task<()>>,
    /// What it created on the web (the comment it posted).
    notice_link: Option<SharedString>,
    /// Whom the editor's `@` offers: the item's participants, as last given to it.
    people: Vec<Participant>,
    /// Looking for the people to mention after an `@`, once the user pauses.
    looking: Option<Task<()>>,
    /// When the newest comment the user saw was said: the ones said after it came while the item
    /// was read, and wait behind a button so what is read does not move. `None` (all drawn)
    /// until its details were read from its source: on opening, every comment shows.
    comments_seen: Option<Timestamp>,
    /// The model is writing its brief: queued or being written by the round running.
    briefing: bool,
    /// No model briefs the items, and the user did not dismiss saying so: the brief's place says
    /// briefs are off.
    briefs_off: bool,
    /// What the user writes when the brief's 👎 asks what was wrong.
    what_was_wrong: Entity<TextareaState>,
    /// The latest 👎's write: what was wrong is kept with it once it is written.
    down_written: Option<DownWritten>,
    _model: Subscription,
    _editor: Subscription,
    _status: Subscription,
    _rules_only: Subscription,
    _dismissed: Subscription,
    /// The order its discussion reads in, as `settings.toml` says.
    order: DiscussionOrder,
    /// What links pointed at in it.
    pointed: pointed::Pointed,
    /// `settings.toml`, where the discussion's order is kept.
    _settings: Option<Subscription>,
}

impl std::fmt::Debug for ItemPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemPanel")
            .field("pending", &self.pending.is_some())
            .field("error", &self.error)
            .field("writing", &self.writing.is_some())
            .field("notice", &self.notice)
            .finish_non_exhaustive()
    }
}

/// An item, in the words and states its header and sections take.
#[derive(Debug, Clone)]
struct Shown {
    item_type: ItemType,
    state: ItemState,
    reference: SharedString,
    title: SharedString,
    state_label: SharedString,
    /// Its page, when it is on the web.
    url: Option<SharedString>,
    /// Who opened it, and what it wants.
    byline: Option<SharedString>,
    /// Who opened it, with their picture's local file once kept: their avatar starts the byline.
    author: Option<(SharedString, Option<std::sync::Arc<std::path::Path>>)>,
    created: Option<TimeShown>,
    labels: Vec<(SharedString, Hsla)>,
    done: bool,
    /// Whether its source has an inbox it can be done in (a ticket has none).
    can_be_done: bool,
    /// Where it stands in its workflow, as its facts say: the "Move to" menu's first entry.
    status: Option<SharedString>,
    /// Who took part: its author, who commented, who reviews; no bot, no team.
    participants: Vec<Participant>,
    parts: Vec<Part>,
    /// What its source lets a click do.
    actions: Vec<ActionShown>,
    /// What the model wrote of it, when it did.
    brief: Option<BriefShown>,
    /// What happened to it, as its source tells, oldest first.
    events: Vec<EventShown>,
}

/// `text`, unless there is nothing in it: a brief's empty body or why is left out, not drawn as an
/// empty line.
fn non_empty(text: &str) -> Option<SharedString> {
    (!text.trim().is_empty()).then(|| SharedString::from(text.to_owned()))
}

/// What stands first in an item's timeline, in its brief's place, as far as its height goes: a
/// conversation's row holding it is measured again when this changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BriefCard {
    /// The brief the model wrote: its id, and how many actions it suggests.
    Written {
        /// The brief's id.
        id: i64,
        /// How many actions it suggests.
        actions: usize,
    },
    /// The model is writing it.
    Pending,
    /// No model writes briefs: the card saying so.
    Off,
}

/// What stands first in an item's timeline, before its conversation: what happened to it (as its
/// source tells, oldest first), then its brief's card. A conversation's rows holding them are
/// built again when this changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lead {
    /// What happened to it.
    pub events: Vec<EventShown>,
    /// Its brief's card, when one is drawn.
    pub brief: Option<BriefCard>,
}

/// What the user accepted of a brief with a click (the brief, the outcome): recorded once the
/// write it asks for starts, not when it is cancelled or refused.
type Accepting = Option<(i64, BriefOutcome)>;

/// An item's brief, in the words its card takes.
#[derive(Debug, Clone)]
struct BriefShown {
    /// Its id, for what the user does with it.
    id: i64,
    title: SharedString,
    body: Option<SharedString>,
    why: Option<SharedString>,
    /// When it was written: "brief · 20 min ago".
    meta: SharedString,
    /// Who sees it and who wrote it.
    provenance: SharedString,
    /// What it suggests, each as the panel offers it.
    actions: Vec<(SuggestedShown, bool)>,
}

/// A suggested action, as a click does it.
#[derive(Debug, Clone)]
enum SuggestedShown {
    /// The item's own Done.
    Done,
    /// An action of its source, as the panel offers it.
    Action(Box<ActionShown>),
}

impl SuggestedShown {
    fn label(&self) -> SharedString {
        match self {
            Self::Done => text("item.done"),
            Self::Action(action) => action.label.clone(),
        }
    }

    /// Its name, recorded when it is clicked.
    fn name(&self) -> &'static str {
        match self {
            Self::Done => Action::MarkDone.name(),
            Self::Action(action) => action.actions.first().map_or("", Action::name),
        }
    }
}

impl BriefShown {
    /// The brief of `view`'s item, when the model wrote one: its suggestions those of `offered`
    /// (what the panel offers now) they name, a suggestion it no longer offers left out.
    fn new(view: &ItemView, offered: &[ActionShown], now: Timestamp) -> Option<Self> {
        let brief = view.row.brief.as_ref()?;
        let written = brief.written.as_ref()?;
        let actions = brief
            .actions
            .iter()
            .filter_map(|suggested| {
                let shown = if suggested.actions == [Action::MarkDone] {
                    (!view.row.done).then_some(SuggestedShown::Done)
                } else {
                    offered
                        .iter()
                        .find(|shown| shown.actions == suggested.actions && !shown.disabled)
                        .cloned()
                        .map(|shown| SuggestedShown::Action(Box::new(shown)))
                }?;
                Some((shown, suggested.primary))
            })
            .collect();
        Some(Self {
            id: brief.id,
            title: written.title.clone().into(),
            body: non_empty(&written.body),
            why: non_empty(&written.why),
            meta: rust_i18n::t!("brief.meta", time = short_time(brief.at, now))
                .into_owned()
                .into(),
            provenance: rust_i18n::t!("brief.provenance", model = written.model.as_str())
                .into_owned()
                .into(),
            actions,
        })
    }
}

impl Shown {
    fn new(view: &ItemView, pointed: &pointed::Pointed, engine: &Engine, now: Timestamp) -> Self {
        let item = &view.row.item;
        let sections = view.sections.as_deref().unwrap_or_default();
        let reference = engine.reference(&item.key);
        let name = |key: &gargouille_model::ItemKey| engine.reference(key);
        let context = actions::Context {
            reference: &reference,
            item_type: item.item_type,
            name: &name,
        };
        let actions = actions::shown(&view.actions, sections, &context);
        let folds = Folds {
            kept: &view.folds,
            opened: &pointed.opened,
            whole: pointed.whole.as_deref(),
        };
        let mut parts = sections::parts(sections, &item.key, folds, engine, &view.avatars, now);
        menus(&mut parts, &view.actions, sections, &reference);
        let status: Option<SharedString> = sections
            .iter()
            .find_map(|section| match section {
                Section::Facts(facts) => facts.iter().find(|fact| fact.label == "status"),
                _ => None,
            })
            .map(|fact| fact.value.clone().into());
        Self {
            brief: BriefShown::new(view, &actions, now),
            events: events::shown(sections),
            item_type: item.item_type,
            state: item.state,
            actions,
            can_be_done: view.actions.contains(&Action::MarkDone),
            status: status.clone(),
            participants: participants(
                item.author
                    .as_deref()
                    .filter(|_| !item.author_is_bot)
                    .map(|author| (author, item.author_avatar.as_deref())),
                sections,
                &view.avatars,
            ),
            reference: reference.into(),
            title: item.title.clone().into(),
            // Where it stands in its workflow when its facts say it ("In Progress"): its colour
            // can't tell those apart. Its state's word otherwise.
            state_label: rust_i18n::t!(
                "item.state_of",
                state = status.unwrap_or_else(|| text(&format!("state.{}", item.state.as_str()))),
                kind = text(&format!("item.kind.{}", item.item_type.as_str()))
            )
            .into_owned()
            .into(),
            url: web_url(&item.url),
            byline: byline(item.author.as_deref(), sections),
            author: item.author.as_ref().map(|author| {
                (
                    SharedString::from(author.clone()),
                    sections::avatar(item.author_avatar.as_deref(), &view.avatars),
                )
            }),
            created: item.created_at.map(|at| TimeShown::new(at, now)),
            labels: item
                .labels
                .iter()
                .map(|label| {
                    let color = label.color.as_deref().and_then(color).unwrap_or(NO_COLOR);
                    (SharedString::from(label.name.clone()), color)
                })
                .collect(),
            done: view.row.done,
            parts,
        }
    }
}

/// Each check of `parts` given its menu: what `offered` (its source's actions) lets it do, with
/// `sections` (its merge box), on the item written `reference`.
fn menus(parts: &mut [Part], offered: &[Action], sections: &[Section], reference: &str) {
    let merge = sections.iter().find_map(|section| match section {
        Section::Merge(merge) => Some(merge),
        _ => None,
    });
    let checks = sections.iter().find_map(|section| match section {
        Section::Checks(checks) => Some(checks),
        _ => None,
    });
    let shown = parts.iter_mut().find_map(|part| match part {
        Part::Checks(shown) => Some(shown),
        _ => None,
    });
    if let (Some(checks), Some(shown)) = (checks, shown) {
        for (check, shown) in checks.iter().zip(shown) {
            shown.menu = actions::check_menu(check, checks, offered, merge, reference);
        }
    }
}

/// Who took part in an item `author` opened, as `sections` tell: its author, who commented, who
/// reviews, each once, in that order; no bot, no team.
fn participants(
    author: Option<(&str, Option<&str>)>,
    sections: &[Section],
    avatars: &sections::Avatars,
) -> Vec<Participant> {
    let mut people: Vec<Participant> = Vec::new();
    let mut add = |who: &str, picture: Option<&str>| {
        if !who.is_empty()
            && !who.starts_with('@')
            && !who.contains(' ')
            && !people.iter().any(|(known, _)| known == who)
        {
            people.push((who.to_owned(), sections::avatar(picture, avatars)));
        }
    };
    if let Some((author, picture)) = author {
        add(author, picture);
    }
    for section in sections {
        match section {
            Section::Discussion(discussion) => discussion
                .comments
                .iter()
                .filter(|comment| !comment.author_is_bot)
                .for_each(|comment| add(&comment.author, comment.avatar.as_deref())),
            Section::Reviews(reviews) => reviews
                .reviewers
                .iter()
                .for_each(|review| add(&review.reviewer, review.avatar.as_deref())),
            _ => {}
        }
    }
    people
}

/// Someone in an item's discussion: their login, their picture where it is kept.
type Participant = (String, Option<std::sync::Arc<std::path::Path>>);

/// "ada wants to merge cache into main" when the facts name the branches, "opened by ada"
/// otherwise; nothing without an author.
fn byline(author: Option<&str>, sections: &[Section]) -> Option<SharedString> {
    let author = author?;
    let line = if let (Some(head), Some(base)) = gargouille_model::change_branches(sections) {
        rust_i18n::t!("item.byline.change", author = author, head = head, base = base)
    } else {
        rust_i18n::t!("item.byline.opened", author = author)
    };
    Some(line.into_owned().into())
}

/// An item's byline: who wants what ("ada wants to merge cache into main"), then when it was
/// opened; nothing when neither is known.
fn render_byline(shown: &Shown) -> Option<gpui_kit::Div> {
    if shown.byline.is_none() && shown.created.is_none() {
        return None;
    }
    // Narrower than the line (a long branch, a narrow margin): it wraps, never runs out (#452).
    // `ItemHeader` does not shrink its byline: `min_w_0` is ours to give (#461).
    Some(
        div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(Space::Xs)
            .children(
                shown
                    .byline
                    .clone()
                    .map(|line| Label::secondary(line).id("item-byline").min_w_0()),
            )
            // The dot and the time keep together: the dot never starts a line alone.
            .children(shown.created.as_ref().map(|created| {
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_x(Space::Xs)
                    .when(shown.byline.is_some(), |time| {
                        time.child(Label::secondary("·").id("item-byline-dot"))
                    })
                    .child(created.element("item-created"))
            })),
    )
}

/// How a write went, said in the margin: announced as `role`, read by its words.
fn said(id: &'static str, role: Role, variant: AlertVariant, words: SharedString) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(role)
        .aria_label(words.clone())
        .child(Alert::new((gpui_kit::ElementId::from(id), "alert"), variant, words))
}

/// The colour of a label as its source writes it (`d73a4a`), grey when it gives none.
pub(crate) fn label_color(written: Option<&str>) -> Hsla {
    written.and_then(color).unwrap_or(NO_COLOR)
}

/// A label's colour as a source writes it (`d73a4a`, `#d73a4a`).
#[allow(
    clippy::disallowed_methods,
    reason = "a label's colour is the forge's, a value of the data that LabelTag takes, not a theme role"
)]
fn color(hex: &str) -> Option<Hsla> {
    let hex = hex.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16)
        .ok()
        .map(|value| gpui_kit::rgb(value).into())
}

impl ItemPanel {
    /// A panel on `model`, from `source` (`None` when its kind is not configured).
    pub fn new(
        bridge: Entity<Bridge>,
        model: Entity<ItemModel>,
        source: Option<SourceIdentity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&model, |panel, _, cx| {
            panel.reshow(cx);
            panel.offer_people(cx);
            cx.notify();
        });
        let home = model.read(cx).key().clone();
        let status = bridge.read(cx).status().clone();
        let briefing = status.read(cx).get().briefs.briefing(&home);
        let status = cx.observe(&status, |panel, status, cx| {
            let key = panel.model.read(cx).key();
            let briefing = status.read(cx).get().briefs.briefing(key);
            if panel.briefing != briefing {
                panel.briefing = briefing;
                cx.notify();
            }
        });
        let inbox = bridge.read(cx).inbox().clone();
        let briefs_off = briefs_off_shown(inbox.read(cx), cx);
        let rules_only = cx.observe(&inbox, |panel, inbox, cx| panel.set_briefs_off(&inbox, cx));
        let dismissed = cx.observe_global::<BriefsOffDismissed>(|panel, cx| {
            let inbox = panel.bridge.read(cx).inbox().clone();
            panel.set_briefs_off(&inbox, cx);
        });
        let order = discussion_order(cx);
        // Drawn again when the order changes, in whichever window it was chosen.
        let settings = SharedSettings::global(cx).map(|shared| {
            cx.observe(&shared, |panel: &mut Self, _, cx| {
                let order = discussion_order(cx);
                if panel.order != order {
                    panel.order = order;
                    cx.notify();
                }
            })
        });
        let (editor, submitted) = Self::new_editor(home, Vec::new(), window, cx);
        let what_was_wrong = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        let mut panel = Self {
            bridge,
            model,
            source: source.unwrap_or(NO_SOURCE),
            shown: None,
            on_start: None,
            on_review: None,
            on_stacked: None,
            stacked: cx.focus_handle(),
            on_reference: None,
            placement: Placement::Alone,
            named_above: false,
            shows: Shows::Whole,
            on_close: None,
            on_brief_settings: None,
            view_facts: Vec::new(),
            pending: None,
            error: None,
            editor,
            writing: None,
            notice: None,
            watch: None,
            ticking: None,
            notice_link: None,
            people: Vec::new(),
            looking: None,
            comments_seen: None,
            briefing,
            briefs_off,
            what_was_wrong,
            down_written: None,
            _model: observe,
            _editor: submitted,
            _status: status,
            _rules_only: rules_only,
            _dismissed: dismissed,
            order,
            pointed: pointed::Pointed::default(),
            _settings: settings,
        };
        panel.reshow(cx);
        panel.offer_people(cx);
        panel
    }

    /// A comment editor on the item `home`, whose `@` offers `people`, its comments posted
    /// through the panel; what follows an `@` is looked for at the item's source.
    fn new_editor(
        home: gargouille_model::ItemKey,
        people: Vec<Person>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<CommentEditorState>, Subscription) {
        let editor = cx.new(|cx| {
            CommentEditorState::new(text("action.comment_placeholder"), window, cx)
                .home(home)
                .people(people)
        });
        let submitted = cx.subscribe_in(
            &editor,
            window,
            |panel, _, event: &CommentEditorEvent, window, cx| match event {
                CommentEditorEvent::Mention(query) => panel.look_for_people(query.clone(), cx),
                CommentEditorEvent::Submit(body) => {
                    let comment = Action::Comment { body: body.clone() };
                    panel.perform(
                        vec![comment],
                        text("action.done.comment"),
                        Some(body.clone()),
                        None,
                        window,
                        cx,
                    );
                }
            },
        );
        (editor, submitted)
    }

    /// What follows an `@` changed to `query` (`None`: no `@` to look for anymore): the search
    /// for the last text stops, and the item's source is searched for this one once the user
    /// pauses ([`PEOPLE_PAUSE`]), the editor saying it searches meanwhile, under the people
    /// already seen.
    fn look_for_people(&mut self, query: Option<String>, cx: &mut Context<Self>) {
        // Dropped: its engine call stops with it.
        self.looking = None;
        let Some(query) = query.filter(|query| !query.trim().is_empty()) else {
            return;
        };
        let said = rust_i18n::t!("item.people.searching", forge = self.source.name).into_owned();
        self.editor.update(cx, |editor, cx| editor.searching(&query, said, cx));
        let key = self.model.read(cx).key().clone();
        let engine = std::sync::Arc::clone(self.bridge.read(cx).engine());
        let editor = self.editor.downgrade();
        self.looking = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(PEOPLE_PAUSE).await;
            let found = engine.people(key, query.clone()).await.unwrap_or_else(|error| {
                tracing::debug!("cannot look for people to mention: {error}");
                Vec::new()
            });
            let people = found.into_iter().map(mentionable).collect();
            let _ = editor.update(cx, |editor, cx| editor.found(&query, people, cx));
        }));
    }

    /// Gives the editor's `@` the item's participants, as its source mentions them and with their
    /// pictures, when they changed: in place, so what is written, the focus and an `@` being
    /// typed stay.
    fn offer_people(&mut self, cx: &mut Context<Self>) {
        let Some(people) = self.shown.as_ref().map(|shown| shown.participants.clone()) else {
            return;
        };
        if people == self.people {
            return;
        }
        let home = self.model.read(cx).key().clone();
        let known = {
            let engine = self.bridge.read(cx).engine();
            people
                .iter()
                .filter_map(|(login, picture)| {
                    let mut person = mentionable(engine.known_person(&home, login)?);
                    person.avatar.clone_from(picture);
                    Some(person)
                })
                .collect()
        };
        self.editor.update(cx, |editor, cx| editor.set_people(known, cx));
        self.people = people;
    }

    /// Offers a preview's "Start a session", which `handler` does (it starts a session about
    /// the item).
    #[must_use]
    pub fn on_start_session(
        mut self,
        handler: impl Fn(&gargouille_model::ItemKey, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> Self {
        self.on_start = Some(std::rc::Rc::new(handler));
        self
    }

    /// Opens the item in a tab of its own on a click on its reference, which `handler` does.
    #[must_use]
    pub fn on_reference(
        mut self,
        handler: impl Fn(&gargouille_model::ItemKey, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> Self {
        self.on_reference = Some(std::rc::Rc::new(handler));
        self
    }

    /// Offers "Review code" when its source offers a review of it, which `handler` does (it
    /// opens the review's tab).
    #[must_use]
    pub fn on_review(
        mut self,
        handler: impl Fn(&gargouille_model::ItemKey, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> Self {
        self.on_review = Some(std::rc::Rc::new(handler));
        self
    }

    /// What choosing one of the changes it holds does, when it is a stack.
    #[must_use]
    pub fn on_stacked(
        mut self,
        handler: impl Fn(&gargouille_model::ItemKey, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> Self {
        self.on_stacked = Some(std::rc::Rc::new(handler));
        self
    }

    /// The focus of the list of what it holds, when it is a stack: where the user comes back to
    /// from one of its changes.
    #[must_use]
    pub fn stacked_focus(&self) -> &gpui_kit::FocusHandle {
        &self.stacked
    }

    /// Whether its item's details were read.
    #[must_use]
    pub fn details_read(&self, cx: &App) -> bool {
        let model = self.model.read(cx);
        model.view().is_some_and(|view| view.sections.is_some())
    }

    /// The stack its item is in and its place there, as its details say.
    #[must_use]
    pub fn stack_place(&self, cx: &App) -> Option<gargouille_model::StackPlace> {
        let sections = self.model.read(cx).view()?.sections.as_deref()?;
        sections.iter().find_map(|section| match section {
            Section::InStack(place) => Some(place.clone()),
            _ => None,
        })
    }

    /// What it holds, when it is a stack: how far it is, then its changes.
    fn render_stack(&self, cx: &App) -> Option<StackBody> {
        let sections = self.model.read(cx).view()?.sections.as_deref()?;
        let stack = sections.iter().find_map(|section| match section {
            Section::Stack(stack) => Some(stack),
            _ => None,
        })?;
        let entries = stacks::entries(stack, self.bridge.read(cx).engine(), self.source);
        let body = StackBody::new("item-stack", text("stack.list"), stacks::bar(stack).label, entries)
            .detail(stacks::detail(stack))
            .track_focus(&self.stacked);
        Some(match self.on_stacked.clone() {
            Some(handler) => body.on_open(move |key, window, cx| handler(key, window, cx)),
            None => body,
        })
    }

    /// Where it shows its item ([`Placement::Alone`] at first).
    #[must_use]
    pub fn placed(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    /// Whether a row of the margin's list above it names the item, as the margin draws it now.
    pub fn set_named_above(&mut self, named: bool, cx: &mut Context<Self>) {
        if self.named_above != named {
            self.named_above = named;
            cx.notify();
        }
    }

    /// Its header leaves the reference out: a row right above says it (its name still does).
    fn reference_left_out(&self) -> bool {
        self.named_above && self.placement != Placement::Own
    }

    /// Shows the item as a view's preview does, on top of the margin: its head, "Start a
    /// session" ([`on_start_session`](Self::on_start_session)) and "Open"
    /// ([`on_reference`](Self::on_reference)), × doing `on_close`.
    #[must_use]
    pub fn preview_head(mut self, on_close: impl Fn(&mut Window, &mut gpui_kit::App) + 'static) -> Self {
        self.shows = Shows::PreviewHead;
        self.on_close = Some(std::rc::Rc::new(on_close));
        self
    }

    /// Shows the item as a view's preview does, under its head: its description, then its
    /// details with `facts` (what the view knows of it) after its own.
    #[must_use]
    pub fn preview_body(mut self, facts: Vec<(SharedString, SharedString)>) -> Self {
        self.shows = Shows::PreviewBody;
        self.view_facts = facts;
        self
    }

    /// Sets what its view knows of the item now, after its own facts.
    pub fn set_view_facts(&mut self, facts: Vec<(SharedString, SharedString)>, cx: &mut Context<Self>) {
        if self.view_facts != facts {
            self.view_facts = facts;
            cx.notify();
        }
    }

    /// The item shown.
    #[must_use]
    pub fn model(&self) -> &Entity<ItemModel> {
        &self.model
    }

    /// Maps the item, as it is now, to what its components take.
    fn reshow(&mut self, cx: &mut Context<Self>) {
        let engine = self.bridge.read(cx).engine();
        let view = self.model.read(cx).view();
        self.shown = view.map(|view| Shown::new(view, &self.pointed, engine, Timestamp::now()));
        // Read from its source since it opened: what it shows now is what the user saw.
        if self.comments_seen.is_none() && self.model.read(cx).fresh() && self.shown.is_some() {
            self.comments_seen = Some(self.newest_comment());
        }
        self.find_pointed(cx);
        self.hand_to_review(cx);
    }

    /// When its newest comment was said; the earliest time when nobody said anything.
    fn newest_comment(&self) -> Timestamp {
        self.comments()
            .map(|comment| comment.at)
            .max()
            .unwrap_or(Timestamp(i64::MIN))
    }

    /// Its comments, as shown.
    fn comments(&self) -> impl Iterator<Item = &sections::CommentShown> {
        self.shown
            .iter()
            .flat_map(|shown| &shown.parts)
            .filter_map(|part| match part {
                Part::Discussion(comments) => Some(comments),
                _ => None,
            })
            .flatten()
    }

    /// How many comments are not drawn yet: said after the newest the user saw, they came
    /// while the discussion was read.
    fn comments_held(&self) -> usize {
        self.comments_seen
            .map_or(0, |seen| self.comments().filter(|comment| comment.at > seen).count())
    }

    /// Draws every comment: the ones that came while the discussion was read go next to the
    /// editor, on top newest first, at the bottom oldest first.
    fn show_held_comments(&mut self, cx: &mut Context<Self>) {
        if self.shown.is_some() {
            self.comments_seen = Some(self.newest_comment());
        }
        cx.notify();
    }

    /// Whether it is on screen: while it is, its running checks are read again and how long they
    /// have run is redrawn every second; a while after it is not, they are left alone. Coming on
    /// screen, its details are read again when stale or old ([`refresh_if_old`](Self::refresh_if_old)).
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown == self.watch.is_some() {
            return;
        }
        if !shown {
            self.watch = None;
            self.ticking = None;
            return;
        }
        let key = self.model.read(cx).key().clone();
        self.watch = Some(self.bridge.read(cx).engine().watch_details(key));
        self.refresh_if_old(cx);
        self.hand_to_review(cx);
        self.ticking = Some(cx.spawn(async move |panel, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let ticked = panel.update(cx, |panel, cx| {
                    if panel.running() {
                        panel.reshow(cx);
                        cx.notify();
                    }
                });
                if ticked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Reads its details again when they are stale (the item changed since, or they were never
    /// read) or were read more than [`SHOWN_FRESH`] ago: shown, or the window coming forward
    /// with it shown (#926). A read in flight is joined, never sent twice.
    pub fn refresh_if_old(&self, cx: &App) {
        let key = self.model.read(cx).key().clone();
        // Fire and forget: the engine logs a failure; what is read comes back as a change.
        drop(
            self.bridge
                .read(cx)
                .engine()
                .refresh_details_if(key, Freshness::Within(SHOWN_FRESH)),
        );
    }

    /// Whether something it shows moves with time: how long a running check has run.
    fn running(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| sections::ticks(&shown.parts))
    }

    /// Marks the item done, or takes it out of done.
    pub fn toggle_done(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let Some(view) = model.view() else { return };
        let (key, done) = (model.key().clone(), view.row.done);
        let engine = std::sync::Arc::clone(self.bridge.read(cx).engine());
        self.error = None;
        self.notice = None;
        self.notice_link = None;
        self.pending = Some(cx.spawn(async move |panel, cx| {
            let outcome = if done {
                engine.reopen(key).await
            } else {
                engine.mark_done(key, Origin::Click).await
            };
            let _ = panel.update(cx, |panel, cx| {
                panel.pending = None;
                panel.error = outcome
                    .err()
                    .map(|error| text("item.write_failed").replace("{}", &error.to_string()).into());
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// What the command palette offers on the item, as its buttons do now: done (or not done)
    /// where the header offers it, then each action its source lets a click do; each its id and
    /// its words. Nothing while a write is in flight, as its buttons wait too.
    pub(crate) fn commands(&self) -> Vec<(SharedString, SharedString)> {
        let Some(shown) = self.shown.as_ref() else {
            return Vec::new();
        };
        if self.shows != Shows::Whole || self.writing.is_some() || self.pending.is_some() {
            return Vec::new();
        }
        let done = (shown.can_be_done || shown.done).then(|| {
            let words = if shown.done { "item.reopen" } else { "item.done" };
            (SharedString::from(DONE), text(words))
        });
        done.into_iter()
            .chain(
                shown
                    .actions
                    .iter()
                    .filter(|action| !action.disabled)
                    .map(|action| (action.id.clone(), action.label.clone())),
            )
            .collect()
    }

    /// Does command `id` of [`commands`](Self::commands), as a click on its button does (asking
    /// first when the button asks).
    pub(crate) fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == DONE {
            self.toggle_done(cx);
            return;
        }
        let action = self
            .shown
            .as_ref()
            .and_then(|shown| shown.actions.iter().find(|action| action.id == id && !action.disabled))
            .cloned();
        if let Some(action) = action {
            self.act(&action, None, window, cx);
        }
    }

    /// Follows whether briefs are off, redrawn only when it changes.
    fn set_briefs_off(&mut self, inbox: &Entity<LiveQuery>, cx: &mut Context<Self>) {
        let off = briefs_off_shown(inbox.read(cx), cx);
        if self.briefs_off != off {
            self.briefs_off = off;
            cx.notify();
        }
    }

    /// Opens the settings where a model for the briefs is chosen, from the card saying briefs are
    /// off, which `handler` does.
    #[must_use]
    pub fn on_brief_settings(mut self, handler: impl Fn(&mut Window, &mut gpui_kit::App) + 'static) -> Self {
        self.on_brief_settings = Some(std::rc::Rc::new(handler));
        self
    }

    /// What [`ItemPanel::brief`] draws: the brief the model wrote; else, while the model writes
    /// it, its card being written; else, with no model, the card saying briefs are off; else
    /// nothing.
    #[must_use]
    pub fn brief_drawn(panel: &Entity<Self>, cx: &gpui_kit::App) -> Option<BriefCard> {
        let panel = panel.read(cx);
        match panel.shown.as_ref().and_then(|shown| shown.brief.as_ref()) {
            Some(brief) => Some(BriefCard::Written {
                id: brief.id,
                actions: brief.actions.len(),
            }),
            None if panel.briefing => Some(BriefCard::Pending),
            None => panel.briefs_off.then_some(BriefCard::Off),
        }
    }

    /// What leads its item's timeline: its events, then the card [`brief_drawn`](Self::brief_drawn)
    /// says.
    #[must_use]
    pub fn lead_drawn(panel: &Entity<Self>, cx: &gpui_kit::App) -> Lead {
        Lead {
            events: panel
                .read(cx)
                .shown
                .as_ref()
                .map_or_default(|shown| shown.events.clone()),
            brief: Self::brief_drawn(panel, cx),
        }
    }

    /// The brief of its item, first in its conversation's timeline, as
    /// [`brief_drawn`](Self::brief_drawn) says: the model's, its suggested actions performed as
    /// the panel performs them (the outward ones asked first), 👍 and 👎 at its foot, what the
    /// user does with it recorded; or its card being written; or the card saying briefs are off,
    /// its button opening their settings, its × dismissing it for good.
    #[must_use]
    pub fn brief(panel: &Entity<Self>, cx: &gpui_kit::App) -> Option<AnyElement> {
        match Self::brief_drawn(panel, cx)? {
            BriefCard::Written { .. } => Self::written_brief(panel, cx).map(IntoElement::into_any_element),
            BriefCard::Pending => Some(Brief::pending("brief-pending", text("brief.pending")).into_any_element()),
            BriefCard::Off => {
                let settings = panel.read(cx).on_brief_settings.clone();
                Some(
                    Brief::off("brief-off", text("brief.off.page"))
                        .when_some(settings, |card, open| {
                            card.on_settings(text("brief.off.settings"), move |_, window, cx| open(window, cx))
                        })
                        .on_close(text("brief.off.dismiss"), |_, _, cx| BriefsOffDismissed::set(true, cx))
                        .into_any_element(),
                )
            }
        }
    }

    /// The card of the brief the model wrote.
    fn written_brief(panel: &Entity<Self>, cx: &gpui_kit::App) -> Option<Brief> {
        let shown = panel.read(cx).shown.as_ref()?.brief.clone()?;
        let rate = |up: bool| {
            let panel = panel.downgrade();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                let _ = panel.update(cx, |panel, cx| panel.rate_brief(up, window, cx));
            }
        };
        let mut card = Brief::new("brief", text("brief.author"), shown.title.clone())
            .meta(shown.meta.clone())
            .when_some(shown.body.clone(), Brief::summary)
            .when_some(shown.why.clone(), Brief::why)
            .provenance(shown.provenance.clone())
            .rating(text("brief.up"), text("brief.down"), rate(true), rate(false))
            .what_was_wrong({
                let weak = panel.downgrade();
                let labels = WhatWasWrongLabels {
                    title: text("brief.wrong.title"),
                    field: text("brief.wrong.field"),
                    send: text("brief.wrong.send"),
                    skip: text("brief.wrong.skip"),
                };
                WhatWasWrong::new(&panel.read(cx).what_was_wrong, labels, move |what, window, cx| {
                    let _ = weak.update(cx, |panel, cx| panel.explain_down(what, window, cx));
                })
            });
        for (index, (suggested, primary)) in shown.actions.iter().enumerate() {
            let panel = panel.downgrade();
            let label = suggested.label();
            card = card.action(label, *primary, move |_, window, cx| {
                let _ = panel.update(cx, |panel, cx| panel.accept_brief(index, window, cx));
            });
        }
        Some(card)
    }

    /// The user clicked the brief's suggestion `index`: done as its button in the panel does it,
    /// recorded as accepted once its write starts.
    fn accept_brief(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(brief) = self.shown.as_ref().and_then(|shown| shown.brief.clone()) else {
            return;
        };
        let Some((suggested, _)) = brief.actions.get(index).cloned() else {
            return;
        };
        let accepted = (brief.id, BriefOutcome::Accepted(suggested.name().to_owned()));
        match suggested {
            SuggestedShown::Done => {
                // Done always starts its write.
                self.record(accepted.0, accepted.1, cx);
                self.toggle_done(cx);
            }
            SuggestedShown::Action(action) => self.act(&action, Some(accepted), window, cx),
        }
    }

    /// The user rated the brief: 👍 (`up`) or 👎.
    fn rate_brief(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .shown
            .as_ref()
            .and_then(|shown| shown.brief.as_ref())
            .map(|brief| brief.id)
        else {
            return;
        };
        let outcome = self.write_outcome(id, if up { BriefOutcome::Up } else { BriefOutcome::Down }, cx);
        if !up {
            // A draft about another brief is not this one's answer.
            if self.down_written.as_ref().is_some_and(|down| down.brief != id) {
                self.what_was_wrong
                    .update(cx, |field, cx| field.set_value("", window, cx));
            }
            self.down_written = Some(DownWritten { brief: id, outcome });
        }
        self.notice = Some(text("brief.rated"));
        cx.notify();
    }

    /// The user said what was wrong, `what`, after the latest 👎: kept as that 👎's detail once
    /// it is written (its outcome's id), whichever brief is shown by then; the field cleared for
    /// the next one. Said in the margin, kept or not.
    fn explain_down(&mut self, what: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(down) = self.down_written.as_ref().map(|down| down.outcome.clone()) else {
            return;
        };
        let engine = std::sync::Arc::clone(self.bridge.read(cx).engine());
        let what = what.to_string();
        #[allow(
            clippy::disallowed_methods,
            reason = "one-shot engine call; its result is said in the margin of a panel still there"
        )]
        cx.spawn(async move |panel, cx| {
            let kept = match down.await {
                Some(outcome) => engine
                    .explain_down(outcome, what)
                    .await
                    .map_err(|error| error.to_string()),
                None => Err(text("brief.wrong.no_down").to_string()),
            };
            let _ = panel.update(cx, |panel, cx| {
                match kept {
                    Ok(()) => panel.notice = Some(text("brief.wrong.kept")),
                    Err(error) => {
                        tracing::warn!("cannot keep what was wrong with a brief: {error}");
                        panel.error = Some(text("brief.wrong.failed").replace("{}", &error).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        self.what_was_wrong
            .update(cx, |field, cx| field.set_value("", window, cx));
    }

    /// Records `outcome` of brief `id`; a failure is only logged: it never stands in the way.
    fn record(&self, id: i64, outcome: BriefOutcome, cx: &mut Context<Self>) {
        // It goes on unawaited.
        drop(self.write_outcome(id, outcome, cx));
    }

    /// [`record`](Self::record), returning the write: it gives the outcome's id (`None` when it
    /// failed), and goes on whether awaited or not.
    fn write_outcome(&self, id: i64, outcome: BriefOutcome, cx: &mut Context<Self>) -> OutcomeWrite {
        let written = self
            .bridge
            .read(cx)
            .engine()
            .record_outcome(id, outcome)
            .map(|result| {
                result
                    .inspect_err(|error| tracing::warn!("cannot record what was done with a brief: {error}"))
                    .ok()
            })
            .boxed()
            .shared();
        let logged = written.clone();
        #[allow(
            clippy::disallowed_methods,
            reason = "one-shot engine call; a failure is logged, the user's click went on"
        )]
        cx.spawn(async move |_, _| logged.await).detach();
        written
    }

    /// Performs `action`'s writes, after asking when it is an outward one (with what the user
    /// writes first, when it takes it); `accepted` is recorded once they start.
    fn act(&mut self, action: &ActionShown, accepted: Accepting, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(input), Some(confirm)) = (action.input, action.confirm.clone()) {
            Self::ask_with(input, confirm, action, accepted, window, cx);
            return;
        }
        let Some(confirm) = action.confirm.clone() else {
            self.perform(action.actions.clone(), action.done.clone(), None, accepted, window, cx);
            return;
        };
        let panel = cx.entity().downgrade();
        let (verb, actions, done) = (action.label.clone(), action.actions.clone(), action.done.clone());
        open_alert_dialog(window, cx, move |_, _| {
            let (panel, actions, done, accepted) = (panel.clone(), actions.clone(), done.clone(), accepted.clone());
            let dialog = AlertDialog::new(
                confirm.title.clone(),
                confirm.description.clone(),
                verb.clone(),
                text("action.cancel"),
            )
            .on_confirm(move |window, cx| {
                let _ = panel.update(cx, |panel, cx| {
                    panel.perform(actions.clone(), done.clone(), None, accepted.clone(), window, cx);
                });
            });
            if confirm.destructive {
                dialog.destructive()
            } else {
                dialog
            }
        });
    }

    /// Asks `confirm` in a dialog where the user writes `input` first, then performs `action`
    /// with it.
    fn ask_with(
        input: actions::Input,
        confirm: actions::Confirm,
        action: &ActionShown,
        accepted: Accepting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.entity().downgrade();
        let (verb, actions, done) = (action.label.clone(), action.actions.clone(), action.done.clone());
        // Whether the source branch goes, when the user may choose: the source's default first.
        let delete_branch = std::rc::Rc::new(std::cell::Cell::new(action.delete_branch));
        let field: Entity<InputState>;
        let body: Entity<TextareaState>;
        // What the dialog holds, built once: the dialog may be built again while open.
        let (element, value): (Drawn, Written) = match input {
            actions::Input::CommitMessage => {
                let proposed = action.proposed.clone().unwrap_or_default();
                body = cx.new(|cx| TextareaState::new(window, cx).rows(4).default_value(proposed));
                let (shown, read) = (body.clone(), body.clone());
                let delete = std::rc::Rc::clone(&delete_branch);
                (
                    std::rc::Rc::new(move |_| {
                        let form = Form::new("item-merge-form", text("action.merge_message")).field(
                            Field::new("item-merge-message-field", text("action.merge_message"))
                                .description(text("action.merge_message_hint"))
                                .control(Textarea::new(
                                    "item-merge-message",
                                    &shown,
                                    text("action.merge_message"),
                                )),
                        );
                        let Some(checked) = delete.get() else {
                            return form.into_any_element();
                        };
                        let delete = std::rc::Rc::clone(&delete);
                        gpui_kit::div()
                            .flex()
                            .flex_col()
                            .gap(Space::Md)
                            .child(form)
                            .child(
                                Checkbox::new("item-merge-delete-branch", text("action.merge_delete_branch"))
                                    .checked(checked)
                                    .on_change(move |checked, window, _| {
                                        delete.set(Some(*checked));
                                        window.refresh();
                                    }),
                            )
                            .into_any_element()
                    }),
                    std::rc::Rc::new(move |cx| read.read(cx).value().to_string()),
                )
            }
            actions::Input::Reviewer => {
                field = cx.new(|cx| InputState::new(window, cx));
                let (shown, read) = (field.clone(), field.clone());
                (
                    std::rc::Rc::new(move |_| {
                        Form::new("item-reviewer-form", text("action.reviewer"))
                            .field(
                                Field::new("item-reviewer-field", text("action.reviewer")).control(Input::new(
                                    "item-reviewer",
                                    &shown,
                                    text("action.reviewer"),
                                )),
                            )
                            .into_any_element()
                    }),
                    std::rc::Rc::new(move |cx| read.read(cx).value().to_string()),
                )
            }
        };
        let verb = match input {
            actions::Input::Reviewer => text("action.request_review.verb"),
            actions::Input::CommitMessage => verb,
        };
        open_dialog(window, cx, move |_, _| {
            let (panel, actions, done, element, value, accepted, delete_branch) = (
                panel.clone(),
                actions.clone(),
                done.clone(),
                element.clone(),
                value.clone(),
                accepted.clone(),
                std::rc::Rc::clone(&delete_branch),
            );
            Dialog::new(confirm.title.clone())
                .description(confirm.description.clone())
                .body(move |_, cx| element(cx))
                .action(text("action.cancel"), false, |_, _, _| {})
                .checked_action(verb.clone(), true, move |_, window, cx| {
                    let written = value(cx);
                    let Some(filled) = actions
                        .iter()
                        .map(|action| input.fill(action, &written, delete_branch.get()))
                        .collect::<Option<Vec<_>>>()
                    else {
                        // Nothing to do it with yet: the dialog stays.
                        return false;
                    };
                    let _ = panel.update(cx, |panel, cx| {
                        panel.perform(filled, done.clone(), None, accepted.clone(), window, cx);
                    });
                    true
                })
        });
    }

    /// Writes a reply to `comment`'s `author` in the editor: their words quoted, then a mention
    /// of them; nothing is posted until the user does.
    fn reply(&self, author: &str, comment: &str, window: &mut Window, cx: &mut Context<Self>) {
        let quoted: Vec<String> = comment
            .lines()
            .map(|line| format!("> {line}").trim_end().to_owned())
            .collect();
        let input = self.editor.read(cx).input().clone();
        // What is written already stays: the reply goes after it.
        let draft = input.read(cx).value().trim_end().to_owned();
        // A comment without words (a review's verdict alone): the mention alone.
        let reply = if quoted.is_empty() {
            format!("@{author} ")
        } else {
            format!("{}\n\n@{author} ", quoted.join("\n"))
        };
        let reply = if draft.is_empty() {
            reply
        } else {
            format!("{draft}\n\n{reply}")
        };
        input.update(cx, |input, cx| input.set_value(reply, window, cx));
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Performs `actions` at the item's source, in order, through the engine (each one logged);
    /// says `done` when they all were, or what the source refused, putting `unsent` (a
    /// comment's text) back in the editor; then reads the item again. What the user `accepted`
    /// of a brief is recorded once the writes start.
    fn perform(
        &mut self,
        actions: Vec<Action>,
        done: SharedString,
        unsent: Option<String>,
        accepted: Accepting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.writing.is_some() {
            // One at a time: what was written stays.
            if let Some(unsent) = unsent {
                self.restore(&unsent, window, cx);
            }
            return;
        }
        if let Some((brief, outcome)) = accepted {
            self.record(brief, outcome, cx);
        }
        let key = self.model.read(cx).key().clone();
        let engine = std::sync::Arc::clone(self.bridge.read(cx).engine());
        let posting = actions.iter().any(|action| matches!(action, Action::Comment { .. }));
        let bridge = self.bridge.clone();
        self.error = None;
        self.notice = None;
        self.notice_link = None;
        self.writing = Some(cx.spawn_in(window, async move |panel, cx| {
            let mut outcome = Ok(());
            let mut link = None;
            for action in actions {
                match engine.perform(key.clone(), action, Origin::Click).await {
                    Ok(receipt) => link = receipt.link.or(link),
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                }
            }
            // Said at once; the actions wait for the item as its source has it now (the change
            // comes back through the bridge), or they would offer what it was.
            let posted = posting && outcome.is_ok();
            let _ = panel.update_in(cx, |panel, window, cx| {
                match outcome {
                    Ok(()) => {
                        panel.notice = Some(done);
                        // Only a page on the web is linked.
                        panel.notice_link = link.as_deref().and_then(web_url);
                    }
                    Err(error) => {
                        panel.error = Some(text("item.action_failed").replace("{}", &error.to_string()).into());
                        if let Some(unsent) = unsent {
                            panel.restore(&unsent, window, cx);
                        }
                    }
                }
                cx.notify();
            });
            let refreshed = engine.refresh_details(key.clone()).await;
            // What it read comes through the bridge: drawn once applied.
            let settled = bridge.update(cx, |bridge, _| bridge.settled());
            let _ = settled.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.writing = None;
                // The user's own comment shows at once, with what came with it; whether the
                // source has it yet or not, nothing after waits for it.
                if posted {
                    panel.show_held_comments(cx);
                }
                if let Err(error) = refreshed
                    && panel.error.is_none()
                {
                    panel.error = Some(text("item.reread_failed").replace("{}", &error.to_string()).into());
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Puts `text` back in the comment editor, when it is empty.
    fn restore(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.read(cx).is_empty(cx) {
            return;
        }
        let input = self.editor.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
    }

    /// The button of `action`: a tool with an icon in a section's title, a button elsewhere.
    fn action_button(&self, action: &ActionShown, cx: &mut Context<Self>) -> Button {
        let button = if action.place == Place::Checks {
            let button =
                Button::icon(action.id.clone(), IconName::Repeat, action.label.clone()).variant(ButtonVariant::Ghost);
            match &action.why {
                Some(why) => button.tooltip(why.clone()),
                None => button,
            }
        } else if action.place == Place::Reviews {
            Button::icon(action.id.clone(), IconName::Plus, action.label.clone()).variant(ButtonVariant::Ghost)
        } else if action.primary {
            Button::new(action.id.clone(), action.label.clone()).variant(ButtonVariant::Primary)
        } else {
            Button::new(action.id.clone(), action.label.clone())
        };
        let clicked = action.clone();
        button
            .size(ControlSize::Sm)
            .disabled(action.disabled || self.writing.is_some())
            .on_click(cx.listener(move |panel, _, window, cx| panel.act(&clicked, None, window, cx)))
    }

    /// Where each of `shown`'s actions goes: the header's are returned (its "Move to" menu
    /// among them), then its More menu's; a merge box's, the checks' or the reviews' join the
    /// header (the More menu for the reviews') when the item has no such section.
    fn extras(
        &self,
        shown: &Shown,
        review: Option<sections::ReviewHandler>,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<ActionShown>, Extras) {
        let has = |wanted: fn(&Part) -> bool| shown.parts.iter().any(wanted);
        let (merge_box, checks, reviews) = (
            has(|part| matches!(part, Part::Merge(_))),
            has(|part| matches!(part, Part::Checks(_))),
            has(|part| matches!(part, Part::Reviews(_))),
        );
        let mut header = Vec::new();
        let mut more = Vec::new();
        let mut moves = Vec::new();
        let panel = cx.entity().downgrade();
        let held = self.comments_held();
        let seen = self.comments_seen;
        let show_held = (held > 0).then(|| {
            let label: SharedString = if held == 1 {
                text("item.comments.new.one")
            } else {
                rust_i18n::t!("item.comments.new.other", count = held)
                    .into_owned()
                    .into()
            };
            Button::new("item-discussion-new", label)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(cx.listener(|panel, _, window, cx| {
                    panel.show_held_comments(cx);
                    // The button is gone: the focus goes to the editor, next to what came.
                    let focus = panel.editor.read(cx).input().read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }))
                .into_any_element()
        });
        let order = self.order;
        let mut extras = Extras {
            seen,
            show_held,
            order,
            review,
            check_act: Some(std::rc::Rc::new(
                move |action: &ActionShown, window: &mut Window, cx: &mut App| {
                    let _ = panel.update(cx, |panel, cx| panel.act(action, None, window, cx));
                },
            )),
            writing: self.writing.is_some(),
            images: sections::ItemImages::of(&shown.parts, order, seen),
            fold: Some(Self::fold_handler(cx)),
            mark: self.mark(),
            discussion: Some(self.discussion_section(cx)),
            ..Extras::default()
        };
        for action in &shown.actions {
            match action.place {
                Place::Editor => {
                    let label = text("action.comment");
                    extras.editor = Some(
                        CommentEditor::new("item-comment", &self.editor, label.clone(), label)
                            .hint(text("action.comment_hint"))
                            .into_any_element(),
                    );
                    extras.reply = Some(Self::reply_handler(cx));
                }
                Place::Merge if merge_box => extras.merge.push(self.action_button(action, cx).into_any_element()),
                Place::Checks if checks => extras.checks = Some(self.action_button(action, cx).into_any_element()),
                Place::Reviews if reviews => {
                    extras.reviews = Some(self.action_button(action, cx).into_any_element());
                }
                Place::Move => moves.push(action.clone()),
                Place::More | Place::Reviews => more.push(action.clone()),
                Place::Header | Place::Merge | Place::Checks => {
                    header.push(self.action_button(action, cx).into_any_element());
                }
            }
        }
        if !moves.is_empty() {
            // Where it may go leads, as a ticket's page has it.
            header.insert(0, self.move_menu(shown.status.clone(), moves, cx).into_any_element());
        }
        (header, more, extras)
    }

    /// Opens the item's review, when it can be reviewed here.
    fn review_handler(&self, cx: &App) -> Option<sections::ReviewHandler> {
        let reviewed = self.model.read(cx).view().is_some_and(|view| {
            view.actions
                .iter()
                .any(|action| matches!(action, Action::Review { .. }))
        });
        let handler = self.on_review.clone().filter(|_| reviewed)?;
        let key = self.model.read(cx).key().clone();
        Some(std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
            handler(&key, window, cx);
        }))
    }

    /// The "Move to" menu: where the item stands, then where its workflow lets it go.
    fn move_menu(&self, status: Option<SharedString>, moves: Vec<ActionShown>, cx: &mut Context<Self>) -> DropdownMenu {
        let panel = cx.entity().downgrade();
        let writing = self.writing.is_some();
        DropdownMenu::new(
            Button::new("item-action-transition", text("action.move"))
                .size(ControlSize::Sm)
                .disabled(writing),
            move |_, _| {
                let menu = match &status {
                    // Where it is: checked, and choosing it moves nothing.
                    Some(status) => Menu::new().item(MenuItem::new(status.clone()).checked(true)),
                    None => Menu::new(),
                };
                moves.iter().fold(menu, |menu, action| {
                    let (panel, clicked) = (panel.clone(), action.clone());
                    menu.item(
                        MenuItem::new(action.label.clone())
                            .disabled(writing)
                            .on_click(move |_, window, cx| {
                                let _ = panel.update(cx, |panel, cx| panel.act(&clicked, None, window, cx));
                            }),
                    )
                })
            },
        )
    }

    /// The header's More menu: opening the item in the browser and copying its link first (what
    /// only reads it, and the only way to its page when the margin lists nothing), then
    /// `actions`.
    fn more_menu(&self, url: Option<SharedString>, actions: Vec<ActionShown>, cx: &mut Context<Self>) -> DropdownMenu {
        let panel = cx.entity().downgrade();
        let writing = self.writing.is_some();
        DropdownMenu::new(
            Button::icon("item-more", IconName::Ellipsis, text("item.more"))
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            move |_, _| {
                let menu = match url.clone() {
                    Some(url) => {
                        let menu = Menu::new().item(browse(url.clone())).item(copy_link(url));
                        if actions.is_empty() { menu } else { menu.separator() }
                    }
                    None => Menu::new(),
                };
                actions.iter().fold(menu, |menu, action| {
                    let (panel, clicked) = (panel.clone(), action.clone());
                    let item = MenuItem::new(action.label.clone())
                        .disabled(writing || action.disabled)
                        .on_click(move |_, window, cx| {
                            let _ = panel.update(cx, |panel, cx| panel.act(&clicked, None, window, cx));
                        });
                    menu.item(if action.confirm.as_ref().is_some_and(|confirm| confirm.destructive) {
                        item.destructive()
                    } else {
                        item
                    })
                })
            },
        )
    }

    /// Whether the discussion is open, and what folds or opens it.
    fn discussion_section(&self, cx: &Context<Self>) -> (bool, sections::SectionHandler) {
        let panel = cx.entity().downgrade();
        (
            !self.pointed.discussion_folded,
            std::rc::Rc::new(move |open, _: &mut Window, cx: &mut App| {
                let _ = panel.update(cx, |panel, cx| {
                    panel.pointed.discussion_folded = !open;
                    cx.notify();
                });
            }),
        )
    }

    /// Keeps a comment folded or opened through the engine: the item, read again, draws it so,
    /// and one a link opened follows that choice from then on.
    fn fold_handler(cx: &mut Context<Self>) -> sections::FoldHandler {
        let panel = cx.entity().downgrade();
        std::rc::Rc::new(move |fold: CommentFold, _: &mut Window, cx: &mut gpui_kit::App| {
            let _ = panel.update(cx, |panel, cx| {
                let key = panel.model.read(cx).key().clone();
                let folded = fold.folded.then(|| fold.comment.clone());
                let call = panel.bridge.read(cx).engine().set_comment_folded(key, fold);
                let bridge = panel.bridge.downgrade();
                #[allow(
                    clippy::disallowed_methods,
                    reason = "one-shot engine call; a failure is logged, the comment stays as it was"
                )]
                cx.spawn(async move |panel, cx| {
                    if let Err(error) = call.await {
                        tracing::warn!("cannot keep a comment folded or opened: {error}");
                        return;
                    }
                    let Some(folded) = folded else { return };
                    // What was kept is shown first: it goes from open to folded at once.
                    if let Ok(settled) = bridge.update(cx, |bridge, _| bridge.settled()) {
                        let _ = settled.await;
                    }
                    let _ = panel.update(cx, |panel, cx| panel.release_opened(&folded, cx));
                })
                .detach();
            });
        })
    }

    /// What a comment's Reply does: its words quoted in the editor, its author mentioned.
    fn reply_handler(cx: &mut Context<Self>) -> sections::ReplyHandler {
        let panel = cx.entity().downgrade();
        std::rc::Rc::new(
            move |author: &str, body: &str, window: &mut Window, cx: &mut gpui_kit::App| {
                let _ = panel.update(cx, |panel, cx| panel.reply(author, body, window, cx));
            },
        )
    }

    fn render_header(
        &self,
        shown: &Shown,
        actions: Vec<AnyElement>,
        more: Vec<ActionShown>,
        review: Option<sections::ReviewHandler>,
        cx: &mut Context<Self>,
    ) -> ItemHeader {
        let preview = self.shows == Shows::PreviewHead;
        // Its state is its mark's colour, said by the mark's name and tooltip.
        let mark = ItemMark::new(shown.item_type, shown.state, self.source).label(
            if preview { "preview-state" } else { "item-state" },
            shown.state_label.clone(),
        );
        let mut header = ItemHeader::new(
            if preview { "preview-header" } else { "item-header" },
            mark,
            shown.reference.clone(),
            shown.title.clone(),
        );
        if self.reference_left_out() {
            header = header.without_reference();
        }
        if let Some(handler) = self.on_reference.clone() {
            let key = self.model.read(cx).key().clone();
            header = header.on_reference(move |_, window, cx| handler(&key, window, cx));
        }
        // Only a page on the web opens: never what another scheme would start. In the margin,
        // its More menu opens it (and its linked row, when listed); a preview has no menu.
        if preview && let Some(url) = shown.url.clone() {
            header = header.tool(
                Button::icon("item-open", IconName::ExternalLink, text("item.open"))
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        // A preview offers no write: its item's own tab does.
        if !preview && (!more.is_empty() || shown.url.is_some()) {
            header = header.tool(self.more_menu(shown.url.clone(), more, cx));
        }
        if let Some(byline) = render_byline(shown) {
            header = header.byline(byline);
        }
        if let Some((name, picture)) = &shown.author {
            header = header.author(name.clone(), picture.clone());
        }
        for (index, (name, color)) in shown.labels.iter().enumerate() {
            // A label longer than the line is cut at its edge (#452). Stopgap: remove once
            // `LabelTag` ellipsizes its name itself (#461).
            header = header.label_tag(
                LabelTag::new(("item-label", index), name.clone(), *color)
                    .max_w_full()
                    .overflow_hidden(),
            );
        }
        if preview {
            return self.preview_actions(header, cx);
        }
        let done = shown.done;
        // Done where its source has an inbox to be done in; taken out of done wherever it is.
        if shown.can_be_done || done {
            header = header.action(
                Button::new(DONE, if done { text("item.reopen") } else { text("item.done") })
                    .variant(if done {
                        ButtonVariant::Outline
                    } else {
                        ButtonVariant::Primary
                    })
                    .size(ControlSize::Sm)
                    .loading(self.pending.is_some())
                    .on_click(cx.listener(|panel, _, _, cx| panel.toggle_done(cx))),
            );
        }
        if let Some(handler) = review {
            header = header.action(
                Button::new("item-review", text("item.review"))
                    .leading_icon(IconName::FileDiff)
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| handler(window, cx)),
            );
        }
        for action in actions {
            header = header.action(action);
        }
        header
    }
}

impl ItemPanel {
    /// A preview's head ends with × (closing it), and offers starting a session about the item
    /// and opening it in its tab.
    fn preview_actions(&self, mut header: ItemHeader, cx: &mut Context<Self>) -> ItemHeader {
        if let Some(close) = self.on_close.clone() {
            header = header.tool(
                Button::icon("preview-close", IconName::Close, text("views.preview.close"))
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| close(window, cx)),
            );
        }
        let key = self.model.read(cx).key().clone();
        if let Some(handler) = self.on_start.clone() {
            let key = key.clone();
            header = header.action(
                Button::new("preview-session", text("views.preview.session"))
                    .leading_icon(IconName::Bot)
                    .variant(ButtonVariant::Primary)
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| handler(&key, window, cx)),
            );
        }
        if let Some(handler) = self.on_reference.clone() {
            header = header.action(
                Button::new("preview-open", text("views.preview.open"))
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| handler(&key, window, cx)),
            );
        }
        header
    }

    /// A preview's body: the item's description, then its details with the view's facts after
    /// its own.
    fn render_preview_body(&self, shown: &Shown, cx: &App) -> AnyElement {
        let mut parts: Vec<Part> = shown
            .parts
            .iter()
            .filter(|part| matches!(part, Part::Description(..) | Part::Facts(_)))
            .cloned()
            .collect();
        if !self.view_facts.is_empty() {
            let view_facts = self
                .view_facts
                .iter()
                .map(|(name, value)| (name.clone(), FactValue::Text(value.clone())));
            match parts.iter_mut().find_map(|part| match part {
                Part::Facts(facts) => Some(facts),
                _ => None,
            }) {
                Some(facts) => facts.extend(view_facts),
                None => parts.push(Part::Facts(view_facts.collect())),
            }
        }
        let mut extras = Extras {
            images: sections::ItemImages::of(&parts, self.order, None),
            ..Extras::default()
        };
        div()
            .flex()
            .flex_col()
            .gap(Space::Lg)
            .children(
                parts
                    .iter()
                    .enumerate()
                    .map(|(index, part)| sections::render(index, part, &mut extras, cx)),
            )
            .into_any_element()
    }
}

impl Render for ItemPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let load_error = self.model.read(cx).error().cloned();
        let body: AnyElement = match self.shown.clone() {
            // Its body shows once it is read: its head says it is loading.
            None if self.shows == Shows::PreviewBody => div().into_any_element(),
            // Not read (yet): its reference still opens it in its tab.
            None => {
                let key = self.model.read(cx).key().clone();
                let mark = ItemMark::new(key.item_type(), ItemState::Unknown, self.source);
                let reference = self.bridge.read(cx).engine().reference(&key);
                let mut header = ItemHeader::new(
                    "item-header",
                    mark,
                    reference,
                    load_error.unwrap_or_else(|| text("item.loading")),
                );
                if self.reference_left_out() {
                    header = header.without_reference();
                }
                if let Some(handler) = self.on_reference.clone() {
                    header = header.on_reference(move |_, window, cx| handler(&key, window, cx));
                }
                self.with_missing(header, cx)
            }
            Some(shown) if self.shows == Shows::PreviewBody => self.render_preview_body(&shown, cx),
            Some(shown) if self.shows == Shows::PreviewHead => self
                .render_header(&shown, Vec::new(), Vec::new(), self.review_handler(cx), cx)
                .into_any_element(),
            Some(shown) => {
                // Read once: the header's button and the changes' link both open it.
                let review = self.review_handler(cx);
                let (actions, more, mut extras) = self.extras(&shown, review.clone(), cx);
                let parts: Vec<AnyElement> = shown
                    .parts
                    .iter()
                    .enumerate()
                    .filter(|(_, part)| !(self.placement == Placement::Own && matches!(part, Part::Links(_))))
                    .map(|(index, part)| sections::render(index, part, &mut extras, cx))
                    .collect();
                // Nobody said anything yet: the discussion is its editor.
                let editor = extras.editor.take().map(|editor| {
                    sections::render_discussion(
                        &[],
                        extras.order,
                        None,
                        Some(editor),
                        sections::DiscussionActions {
                            section: extras.discussion.as_ref(),
                            ..sections::DiscussionActions::default()
                        },
                        None,
                        |_| None,
                    )
                });
                let header = self.render_header(&shown, actions, more, review, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(Space::Lg)
                    .child(self.with_missing(header, cx))
                    .children(
                        self.error
                            .clone()
                            .map(|error| said("item-error", Role::Alert, AlertVariant::Destructive, error)),
                    )
                    .children(self.notice.clone().map(|notice| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(Space::Xs)
                            .child(said("item-action-result", Role::Status, AlertVariant::Success, notice))
                            .children(
                                self.notice_link
                                    .clone()
                                    .map(|url| Link::new("item-action-result-link", text("action.result_link"), url)),
                            )
                    }))
                    .children(self.render_stack(cx))
                    .children(parts)
                    .children(editor)
                    .children(load_error.map(|error| Label::secondary(error).id("item-details-error")))
                    .into_any_element()
            }
        };
        let id = match self.shows {
            Shows::Whole => "item-panel",
            Shows::PreviewHead => "preview-head",
            Shows::PreviewBody => "preview-body",
        };
        div()
            .id(id)
            .test_support()
            .role(Role::Region)
            .aria_label(text("item.panel"))
            .w_full()
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_text_of_a_brief_is_left_out() {
        assert_eq!(non_empty(""), None);
        assert_eq!(non_empty("  \n"), None);
        assert_eq!(
            non_empty("The lint fails."),
            Some(SharedString::from("The lint fails."))
        );
    }
}
