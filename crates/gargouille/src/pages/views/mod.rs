//! Views, in the Views place: its list of views in groups (the built-in ones, then the user's in
//! the groups they chose, then each connection's lists and boards) with their counts ([`ViewsPanel`]); a
//! view chosen opens in its own tab ([`OpenView`]), where its page ([`ViewPage`]) shows what it
//! keeps as a list in groups, or as a board in the columns of the board feed, a filter field as
//! wide as either over it, and the selected item previewed in the margin.
//!
//! What a view keeps is the engine's query ([`gargouille_engine::Engine::view`]), kept current
//! by the bridge as the inbox is. The user makes a view, or edits one, in a dialog of feeds,
//! filters, grouping and display ([`open_view_form`]).

mod form;
mod page;

use gargouille_engine::{Display, GroupBy, ViewId, ViewInfo};
use gargouille_model::ItemType;
use gargouille_ui::{GroupedList, IconName, ListGroup, SidebarItem};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, ElementId, Entity, EventEmitter, FocusHandle, SharedString, Subscription, Window, div};

pub use self::form::{FormDone, FormOpening, filter_summary, open_view_form};
pub use self::page::{ItemHandler, ViewPage};
use crate::state::{Bridge, ViewList};
use crate::text;

/// A view chosen in the list, to open in its tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenView(pub ViewId);

/// What view `info` is called: a built-in one's name, a list's or a board's feed's, the one the user gave.
#[must_use]
pub fn name(info: &ViewInfo) -> SharedString {
    match (&info.id, &info.feed, &info.saved) {
        (ViewId::List(id) | ViewId::Board(id), feed, _) => feed
            .as_ref()
            .and_then(|feed| feed.name.clone())
            .unwrap_or_else(|| id.clone())
            .into(),
        (ViewId::Saved(id), _, saved) => saved
            .as_ref()
            .map_or_else(|| id.to_string(), |saved| saved.name.clone())
            .into(),
        (id, _, _) => text(&format!("views.built_in.{}", slug(id))),
    }
}

/// The icon of view `info`, in the list and on its tab: a user's view's says what it shows (a
/// board, one type of item, one repository), or that it filters.
#[must_use]
pub fn icon(info: &ViewInfo) -> IconName {
    match &info.id {
        ViewId::ReviewRequests => IconName::Eye,
        ViewId::Authored => IconName::GitPullRequest,
        ViewId::Assigned => IconName::ListChecks,
        ViewId::List(_) => IconName::ListFilter,
        ViewId::Board(_) => IconName::LayoutDashboard,
        ViewId::Saved(_) => {
            let Some(saved) = &info.saved else {
                return IconName::ListFilter;
            };
            if saved.display == Display::Board {
                return IconName::LayoutDashboard;
            }
            match (saved.query.types.as_slice(), saved.query.containers.len()) {
                ([ItemType::PullRequest], _) => IconName::GitPullRequest,
                ([ItemType::MergeRequest], _) => IconName::GitMerge,
                ([ItemType::Ticket], _) => IconName::Ticket,
                (_, 1) => IconName::FolderGit2,
                _ => IconName::ListFilter,
            }
        }
    }
}

/// How view `info` puts its items in groups: a built-in one by state; a board's by its columns
/// (`None`); the user's as they chose.
#[must_use]
pub fn group_by(info: &ViewInfo) -> Option<GroupBy> {
    match (&info.id, &info.saved) {
        (ViewId::Board(_), _) => None,
        (_, Some(saved)) => Some(saved.group_by),
        _ => Some(GroupBy::State),
    }
}

/// Whether view `info` is the user's and every feed it reads was removed: it keeps nothing.
#[must_use]
pub fn feeds_gone(info: &ViewInfo) -> bool {
    info.saved
        .as_ref()
        .is_some_and(|saved| !saved.query.feeds.is_empty() && info.missing_feeds.len() >= saved.query.feeds.len())
}

/// Whether view `info` shows as a board: a board feed's, or one the user made a board.
#[must_use]
pub fn is_board(info: &ViewInfo) -> bool {
    match (&info.id, &info.saved) {
        (ViewId::Board(_), _) => true,
        (_, Some(saved)) => saved.display == Display::Board,
        _ => false,
    }
}

/// A name for view `id` in ids and translation keys.
fn slug(id: &ViewId) -> String {
    match id {
        ViewId::ReviewRequests => "review_requests".to_owned(),
        ViewId::Authored => "authored".to_owned(),
        ViewId::Assigned => "assigned".to_owned(),
        ViewId::List(feed) => format!("list-{feed}"),
        ViewId::Board(feed) => format!("board-{feed}"),
        ViewId::Saved(id) => format!("saved-{id}"),
    }
}

/// The element id of view `id`'s entry in the list.
#[must_use]
pub fn entry_id(id: &ViewId) -> ElementId {
    ElementId::Name(format!("view-{}", slug(id)).into())
}

/// The list of views, in the Views place.
pub struct ViewsPanel {
    list: Entity<ViewList>,
    /// The view the active tab shows, if one.
    selected: Option<ViewId>,
    /// The list's: one tab stop whose arrows move through the views.
    focus: FocusHandle,
    _list: Subscription,
}

impl std::fmt::Debug for ViewsPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewsPanel")
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<OpenView> for ViewsPanel {}

impl ViewsPanel {
    /// The views of `bridge`.
    pub fn new(bridge: &Entity<Bridge>, cx: &mut Context<Self>) -> Self {
        let list = bridge.read(cx).views().clone();
        let observe = cx.observe(&list, |_, _, cx| cx.notify());
        Self {
            list,
            selected: None,
            focus: cx.focus_handle(),
            _list: observe,
        }
    }

    /// Chooses view `id`: it is selected, and opened in its tab ([`OpenView`]).
    pub fn select(&mut self, id: ViewId, cx: &mut Context<Self>) {
        self.set_selected(Some(id.clone()), cx);
        cx.emit(OpenView(id));
    }

    /// Selects view `id` without opening it: the list follows the active tab.
    pub fn set_selected(&mut self, id: Option<ViewId>, cx: &mut Context<Self>) {
        if self.selected != id {
            self.selected = id;
            cx.notify();
        }
    }

    /// Whether the keyboard is in the list: its panel's actions show.
    #[must_use]
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// How many views there are.
    #[must_use]
    pub fn count(&self, cx: &App) -> usize {
        self.list.read(cx).views().len()
    }

    /// The views in their groups, in order: the built-in ones, then the user's in the groups
    /// they chose (in the order each was first used), then each connection's lists and boards (titled by
    /// the connection).
    fn groups(views: &[ViewInfo]) -> Vec<(SharedString, Vec<&ViewInfo>)> {
        fn add<'a>(groups: &mut Vec<(SharedString, Vec<&'a ViewInfo>)>, title: SharedString, view: &'a ViewInfo) {
            match groups.iter_mut().find(|(group, _)| *group == title) {
                Some((_, members)) => members.push(view),
                None => groups.push((title, vec![view])),
            }
        }
        let mut built_in = Vec::new();
        let mut places: Vec<(SharedString, Vec<&ViewInfo>)> = Vec::new();
        let mut connections: Vec<(SharedString, Vec<&ViewInfo>)> = Vec::new();
        for view in views {
            match (&view.feed, &view.saved) {
                (_, Some(saved)) => add(&mut places, saved.place.clone().into(), view),
                (Some(feed), None) => add(&mut connections, feed.connection.clone().into(), view),
                (None, None) => built_in.push(view),
            }
        }
        let mut groups = vec![(text("views.group.built_in"), built_in)];
        groups.extend(places);
        groups.extend(connections);
        groups
    }

    /// The groups the user put their views in, in the order of the list.
    #[must_use]
    pub fn places(&self, cx: &App) -> Vec<String> {
        let mut places: Vec<String> = Vec::new();
        for view in self.list.read(cx).views() {
            if let Some(saved) = &view.saved
                && !places.contains(&saved.place)
            {
                places.push(saved.place.clone());
            }
        }
        places
    }

    /// The view at `place` (its group's, then its own), as the list holds it now.
    fn id_at(&self, (group, row): (usize, usize), cx: &App) -> Option<ViewId> {
        let groups = Self::groups(self.list.read(cx).views());
        groups
            .get(group)
            .and_then(|(_, members)| members.get(row))
            .map(|view| view.id.clone())
    }
}

impl Render for ViewsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.list.read(cx);
        let groups = Self::groups(list.views());
        let selected = groups.iter().enumerate().find_map(|(at, (_, members))| {
            members
                .iter()
                .position(|view| Some(&view.id) == self.selected.as_ref())
                .map(|row| (at, row))
        });
        let mut grouped = GroupedList::new("views-list", text("views.list"));
        for (at, (title, members)) in groups.iter().enumerate() {
            let members: Vec<_> = members.iter().map(|&view| view.clone()).collect();
            let (count, selected, panel) = (members.len(), self.selected.clone(), cx.entity());
            let row = move |at: usize, _: &mut Window, _: &mut App| {
                let view = &members[at];
                let (id, panel) = (view.id.clone(), panel.clone());
                SidebarItem::new(entry_id(&view.id), name(view))
                    .icon(icon(view))
                    .count(view.count)
                    .active(selected.as_ref() == Some(&view.id))
                    .on_click(move |_, _, cx| panel.update(cx, |panel, cx| panel.select(id.clone(), cx)))
            };
            grouped = grouped.group(
                ListGroup::new(ElementId::Name(format!("views-group-{at}").into()), title.clone())
                    .open(true)
                    .rows(count, row),
            );
        }
        div().id("views").size_full().child(grouped.keys(
            &self.focus,
            selected,
            cx.listener(|panel, place: &(usize, usize), _, cx| {
                if let Some(id) = panel.id_at(*place, cx) {
                    panel.select(id, cx);
                }
            }),
        ))
    }
}
