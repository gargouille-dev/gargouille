//! The window's frame (frame H): a rail of places, the place's list, the open tabs over what is
//! open, the status bar under them. Assembled from `gargouille-ui`'s navigation ([`AppFrame`]);
//! switching places changes only the list.
//!
//! What is open is a page ([`Document`]): the conversation in the reading column (or, for an item
//! with none yet, where it starts: [`ConversationStart`]), and a margin beside it, always shown:
//! the items it links on top, so that choosing one moves nothing, and the chosen one under them
//! (the tab's own item at first).
//!
//! The list has one width for every place ([`SidePanelWidth`], stored in `ui.toml` by the
//! workspace), and the tabs are the same whatever the place: anything opened is a tab.
//! They come back when Gargouille, or its window, opens again: the
//! workspace keeps what is open ([`OpenTabs`], in `ui.toml`), and each
//! tab waits until it is looked at (the `waiting` module).

mod commands;
mod palette;
mod status;
mod stopped;
mod tabs;
mod update_notice;
pub(crate) mod version;
mod waiting;
mod window_chrome;

use std::sync::Arc;

use gargouille_model::agent::{FirstMessage, FirstReview, SessionAbout, SessionKey, StartOptions};
use gargouille_model::{
    ItemKey, ItemLink, ItemRef, ItemState, ItemType, LinkTarget, SourceIdentity, StackProgress, Timestamp,
};
use std::rc::Rc;

use gargouille_engine::{Display, GroupBy, ViewDefinition, ViewId, ViewInfo, ViewQuery};
use gargouille_ui::{
    AgentState, AlertDialog, AlertVariant, AppFrame, Button, ButtonVariant, Collapsible, Composer, ComposerEvent,
    ComposerState, ConversationStart, Document, DocumentHead, DropdownMenu, Empty, Hint, IconName, Item, ItemIcon,
    ItemMark, ItemSize, Menu, MenuItem, Notification, PanelHeader, Prompt, Rail, RailItem, SidePanel, SourceMark,
    Spinner, StackStrip, StackStripLabels, StackTarget, Tab, TabBar, TabVariant, open_alert_dialog, push_notification,
    tokens::{ControlSize, Space, Width},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, App, ClickEvent, Context, ElementId, Entity, FocusHandle, Focusable as _, Pixels, Role,
    SharedString, Subscription, TestSupportExt as _, WeakEntity, Window, div,
};

use self::palette::Palette;
use self::status::StatusBarView;
pub use self::stopped::Stopped;
use self::tabs::{CenterFocus, TabId, Tabs};
use self::waiting::Waiting;
pub(crate) use self::window_chrome::MayClose;
pub use self::window_chrome::WindowChrome;
use crate::common::actions::{ShowAgents, ShowInbox, ShowViews, ToggleSidePanel};
use crate::config::open_tabs::{OpenTabs, Opened};
use crate::config::shared_settings::SharedSettings;
use crate::config::ui_state::BriefsOffDismissed;
use crate::pages::inbox::{AddConnection, InboxView};
use crate::pages::review::{ReviewPage, SendToAgent};
use crate::pages::sessions::{
    DraftEvent, DraftPanel, ItemAbout, Known, Listed, Margin, OpenHandler, OpenSession, Reads, SessionDetails,
    SessionFolders, SessionPanel, SessionStart, SessionsView, StartEvent, StartSession, StartedSession,
    conversation_start, first_message, item_about, listed_in, start_column, start_problem, starting_column,
};
use crate::pages::settings::{OpenPage, Section, SettingsDialog, SettingsPage, add_connection};
use crate::pages::views::{FormDone, FormOpening, ItemHandler, OpenView, ViewPage, ViewsPanel, open_view_form};
use crate::parts::item::{ItemPanel, OnTheCode, OpenItem, Placement};
use crate::parts::item_list::StartWith;
use crate::parts::item_menu::ActiveConversation;
use crate::parts::tell::told;
use crate::state::{Bridge, ConnectionsStore, ItemModel, SessionModel, briefs_off_shown, session_title, stacks};
use crate::{Setup, text};

#[cfg(doc)]
use gargouille_ui::SidePanelWidth;

/// A place of the rail: what the list beside it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The items that need the user, or can wait.
    Inbox,
    /// Sessions with coding agents.
    Agents,
    /// Saved views of items.
    Views,
}

impl Place {
    /// The places of the rail, top to bottom.
    pub const ALL: [Self; 3] = [Self::Inbox, Self::Agents, Self::Views];

    fn id(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Agents => "agents",
            Self::Views => "views",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Inbox => IconName::Inbox,
            Self::Agents => IconName::Bot,
            Self::Views => IconName::LayoutDashboard,
        }
    }

    fn name(self) -> SharedString {
        text(&format!("place.{}", self.id()))
    }

    /// The action that shows it, its keys bound in `init`.
    fn action(self) -> &'static dyn Action {
        match self {
            Self::Inbox => &ShowInbox,
            Self::Agents => &ShowAgents,
            Self::Views => &ShowViews,
        }
    }
}

/// What a tab keeps of its page: the linked item chosen in its margin.
#[derive(Default)]
struct Page {
    /// The linked item shown under the margin's list, when it is not the tab's own.
    chosen: Option<Chosen>,
}

/// Where the user asks to go: an item, at what the link naming it points at when one does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The item.
    pub item: ItemKey,
    /// The link followed; `None` for the item itself.
    pub link: Option<ItemLink>,
}

impl From<ItemKey> for Destination {
    fn from(item: ItemKey) -> Self {
        Self { item, link: None }
    }
}

impl From<ItemLink> for Destination {
    fn from(link: ItemLink) -> Self {
        Self {
            item: link.key.clone(),
            link: Some(link),
        }
    }
}

/// A linked item chosen in a tab's margin.
struct Chosen {
    key: ItemKey,
    panel: Entity<ItemPanel>,
}

/// A conversation in a tab: its panel (the conversation and the composer), its details, the
/// shared model.
struct Conversation {
    key: SessionKey,
    model: Entity<SessionModel>,
    panel: Entity<SessionPanel>,
    /// Its details, in the margin: sub-agents, background work.
    details: Entity<SessionDetails>,
    _model: Subscription,
    /// The head says where its agent stands, as its panel does.
    _panel: Subscription,
    /// Its panel and details open sessions too: a sub-agent, a parent; its panel an item (a pull
    /// request opened).
    _opens: [Subscription; 3],
}

/// Where an item's conversation starts, before its first message: the composer, and what the
/// agent will read.
struct Start {
    composer: Entity<ComposerState>,
    /// The items the user left out of what the agent reads.
    left_out: Vec<ItemKey>,
    /// Its session's start, as a draft's: the agent, where it runs, the first message's start.
    /// Dropped with the tab, a start going on stops and leaves nothing.
    session: Entity<SessionStart>,
    /// The first message sent, until the session started: written there, or review comments.
    sending: Option<First>,
    _subscriptions: [Subscription; 3],
}

/// An open item: its conversation in the reading column (or where it starts), the item in the
/// margin; what its tab shows until the item is read.
struct ItemTab {
    key: ItemKey,
    model: Entity<ItemModel>,
    panel: Entity<ItemPanel>,
    /// What the inbox said it was, when it was opened.
    known: Option<(ItemType, ItemState)>,
    /// The conversation about it, once there is one.
    conversation: Option<Conversation>,
    start: Start,
    page: Page,
    _model: Subscription,
    /// The sessions: one about the item, started elsewhere, shows here.
    _sessions: Subscription,
}

impl ItemTab {
    /// Shows `conversation` in the column, the item's brief leading it.
    fn show(&mut self, conversation: Conversation, cx: &mut App) {
        let item = self.panel.clone();
        conversation
            .panel
            .update(cx, |panel, cx| panel.lead_with_item(item, cx));
        self.conversation = Some(conversation);
    }
}

/// An open session: its conversation, the item it is about in the margin.
struct SessionTab {
    conversation: Conversation,
    /// The item it is about, under the margin's list.
    home: Option<(ItemKey, Entity<ItemPanel>)>,
    page: Page,
}

/// A new session before its first message: its draft.
struct DraftTab {
    panel: Entity<DraftPanel>,
    /// What it tells (its session started, Settings asked for); following it.
    _subscriptions: [Subscription; 2],
}

/// An open view: its page (the list or the board, the preview).
struct ViewTab {
    id: ViewId,
    page: Entity<ViewPage>,
    /// Following the page, and the sessions it asks to start with its items.
    _page: [Subscription; 2],
}

/// An open review of a pull or merge request: its changes, its threads, the review written.
struct ReviewTab {
    key: ItemKey,
    page: Entity<ReviewPage>,
    /// Its head (the commits, the drafts' count) follows the page.
    _page: Subscription,
    /// The comments it sends to the agent.
    _sends: Subscription,
}

/// Something open in a tab: an item, a session, a view, a review or a settings page.
enum OpenTab {
    Item(Box<ItemTab>),
    Session(Box<SessionTab>),
    Draft(DraftTab),
    View(ViewTab),
    Review(ReviewTab),
    /// One of a frame before this one, not looked at yet.
    Waiting(Waiting),
}

/// The session's composer `to` takes the place of `from`, its start's: what was written there
/// while the session started, and the focus when it had it.
fn written_meanwhile(from: &Entity<ComposerState>, to: &Entity<ComposerState>, window: &mut Window, cx: &mut App) {
    let (from, to) = (from.read(cx).input().clone(), to.read(cx).input().clone());
    let rest = from.read(cx).content();
    if !rest.text().trim().is_empty() {
        to.update(cx, |to, cx| to.set_value(rest, window, cx));
        from.update(cx, |from, cx| from.set_value("", window, cx));
    }
    if from.read(cx).focus_handle(cx).contains_focused(window, cx) {
        let focus = to.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }
}

/// The first message of a session being started.
#[derive(Clone)]
enum First {
    /// What the user wrote where a conversation about an item starts.
    Written(Prompt),
    /// Review comments picked to give the agent.
    Review(SendToAgent),
}

impl OpenTab {
    /// What it shows, to find it again; a draft is nothing yet.
    fn opened(&self) -> Option<Opened> {
        Some(match self {
            Self::Item(tab) => Opened::Item(tab.key.clone()),
            Self::Session(tab) => Opened::Session(tab.conversation.key),
            Self::Draft(_) => return None,
            Self::View(tab) => Opened::View(tab.id.clone()),
            Self::Review(tab) => Opened::Review(tab.key.clone()),
            Self::Waiting(waiting) => waiting.opened.clone(),
        })
    }

    /// The view it shows, if it shows one.
    fn view(&self) -> Option<&ViewId> {
        match self {
            Self::View(tab) => Some(&tab.id),
            _ => None,
        }
    }

    /// The item it shows, if it shows one.
    fn item(&self) -> Option<&ItemKey> {
        match self {
            Self::Item(tab) => Some(&tab.key),
            _ => None,
        }
    }

    /// The item it shows, for the inbox to select: the item chosen in its margin, else its own
    /// (an item's tab its item, a session's the item it is about).
    fn shown_item(&self) -> Option<&ItemKey> {
        match self {
            Self::Item(tab) => Some(tab.page.chosen.as_ref().map_or(&tab.key, |chosen| &chosen.key)),
            Self::Session(tab) => tab
                .page
                .chosen
                .as_ref()
                .map(|chosen| &chosen.key)
                .or(tab.home.as_ref().map(|(key, _)| key)),
            Self::Draft(_) | Self::View(_) | Self::Review(_) | Self::Waiting(_) => None,
        }
    }

    /// The conversation it shows, if it shows one: a session's, an item's.
    fn conversation(&self) -> Option<&Conversation> {
        match self {
            Self::Item(tab) => tab.conversation.as_ref(),
            Self::Session(tab) => Some(&tab.conversation),
            Self::Draft(_) | Self::View(_) | Self::Review(_) | Self::Waiting(_) => None,
        }
    }

    /// The session it shows, if it shows one.
    fn session(&self) -> Option<SessionKey> {
        self.conversation().map(|conversation| conversation.key)
    }

    /// Its page, when it has a margin.
    fn page_mut(&mut self) -> Option<&mut Page> {
        match self {
            Self::Item(tab) => Some(&mut tab.page),
            Self::Session(tab) => Some(&mut tab.page),
            Self::Draft(_) | Self::View(_) | Self::Review(_) | Self::Waiting(_) => None,
        }
    }
}

/// The tabs changed: one opened, closed, or came to the front ([`Shell::open_tabs`]).
#[derive(Debug, Clone, Copy)]
pub struct TabsChanged;

/// The frame of a running engine: the places, their lists, the tabs.
pub struct Shell {
    /// The title bar, the window's.
    chrome: Entity<WindowChrome>,
    setup: Arc<Setup>,
    /// Where new sessions are made.
    folders: SessionFolders,
    bridge: Entity<Bridge>,
    connections: Entity<ConnectionsStore>,
    open_page: OpenPage,
    place: Place,
    inbox: Entity<InboxView>,
    sessions: Entity<SessionsView>,
    views: Entity<ViewsPanel>,
    status: Entity<StatusBarView>,
    tabs: Tabs<OpenTab>,
    /// A view just stored, to open once the list has it.
    pending_view: Option<ViewId>,
    /// The list was asked for (a place clicked, the shortcut) while it was left out of a window
    /// too narrow for it: its place is selected in the rail and the status bar says why the list
    /// is hidden. The page keeps its room.
    list_wanted: bool,
    /// The command palette, in the title bar.
    palette: Entity<Palette>,
    /// Where the focus goes once the last tab closes: "New session".
    focus: CenterFocus,
    /// The focus of the strip over a change of a stack: its one button naming the change's place.
    strip: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl gpui_kit::EventEmitter<TabsChanged> for Shell {}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shell")
            .field("place", &self.place)
            .field("tabs", &self.tabs.iter().map(OpenTab::opened).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Shell {
    /// The frame on `bridge`'s engine, with the window's `connections`, its `settings` and the tabs
    /// of the frame before it (`open`); on the inbox.
    pub(crate) fn new(
        connections: &Entity<ConnectionsStore>,
        bridge: Entity<Bridge>,
        settings: &Entity<SettingsDialog>,
        open: OpenTabs,
        chrome: Entity<WindowChrome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let open_page = SettingsDialog::opener(settings);
        let connections = connections.clone();
        let setup = Arc::clone(connections.read(cx).setup());
        let shared = SharedSettings::install(setup.settings.clone(), cx);
        let folders = SessionFolders::new(shared, setup.data(), setup.home.clone());
        let sources: Vec<SourceIdentity> = setup.kinds.iter().map(|kind| kind.identity()).collect();
        let no_connections = connections.read(cx).all().is_empty();
        let inbox = cx.new(|cx| InboxView::new(&bridge, sources.clone(), no_connections, cx));
        let sessions = cx.new(|cx| SessionsView::new(&bridge, sources, cx));
        let views = cx.new(|cx| ViewsPanel::new(&bridge, cx));
        let status = cx.new(|cx| StatusBarView::new(bridge.clone(), cx));
        let palette = {
            let (shell, engine) = (cx.weak_entity(), Arc::clone(bridge.read(cx).engine()));
            cx.new(|cx| Palette::new(shell, engine, window, cx))
        };
        let listed = bridge.read(cx).sessions().clone();
        let subscriptions = vec![
            cx.subscribe_in(&inbox, window, |shell, _, OpenItem(key), window, cx| {
                shell.open_item(key.clone(), window, cx);
            }),
            cx.subscribe_in(&inbox, window, |shell, _, AddConnection, window, cx| {
                shell.add_connection(window, cx);
            }),
            cx.subscribe_in(&inbox, window, |shell, _, StartWith(items), window, cx| {
                shell.open_draft(items.clone(), window, cx);
            }),
            // The views' menus say what the connections say.
            cx.observe(&connections, |_, _, cx| cx.notify()),
            cx.subscribe_in(&sessions, window, |shell, _, OpenSession(key), window, cx| {
                shell.open_session(*key, window, cx);
            }),
            cx.subscribe_in(&sessions, window, |shell, _, StartSession, window, cx| {
                shell.new_session(window, cx);
            }),
            // The frame draws the window's title.
            cx.observe(&chrome, |_, _, cx| cx.notify()),
            // Its count and whether something needs the user show in the frame.
            cx.observe(&inbox, |_, _, cx| cx.notify()),
            // The frame draws the status bar it says.
            cx.observe(&status, |_, _, cx| cx.notify()),
            cx.observe(&sessions, |_, _, cx| cx.notify()),
            cx.subscribe_in(&views, window, |shell, _, OpenView(id), window, cx| {
                shell.open_view(id.clone(), window, cx);
            }),
            cx.observe_in(&views, window, |shell, _, window, cx| {
                shell.follow_views(window, cx);
                shell.settle_waiting(window, cx);
                cx.notify();
            }),
            // The sessions read: the tabs waiting for them are named, or go with one deleted.
            cx.observe_in(&listed, window, |shell, _, window, cx| {
                shell.settle_waiting(window, cx);
            }),
        ];
        let mut frame = Self {
            setup,
            folders,
            chrome,
            bridge,
            connections,
            open_page,
            place: Place::Inbox,
            inbox,
            sessions,
            views,
            status,
            tabs: tabs_of(open),
            pending_view: None,
            list_wanted: false,
            palette,
            focus: CenterFocus::new(cx),
            strip: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        // What the lists already say (the window opened again on a running engine).
        frame.settle_waiting(window, cx);
        frame.follow_active(cx);
        frame
    }

    /// What is open, for the next frame: its tabs in order, but the drafts, and the one in
    /// front; a draft in front leaves the place to its neighbour, as closing it does.
    #[must_use]
    pub fn open_tabs(&self) -> OpenTabs {
        let kept: Vec<Option<Opened>> = self.tabs.iter().map(OpenTab::opened).collect();
        let active = self.tabs.active_index().and_then(|active| {
            let before = kept.iter().take(active).flatten().count();
            let last = kept.iter().flatten().count().checked_sub(1)?;
            Some(before.min(last))
        });
        OpenTabs {
            tabs: kept.into_iter().flatten().collect(),
            active,
        }
    }

    /// Puts `tab` in front: in the place of the one waiting to show the same, else after the
    /// others.
    fn put(&mut self, tab: OpenTab) {
        let opened = tab.opened();
        let waiting = self
            .tabs
            .find(|open| matches!(open, OpenTab::Waiting(waiting) if Some(&waiting.opened) == opened.as_ref()));
        match waiting.and_then(|index| Some((index, self.tabs.id(index)?))) {
            Some((index, id)) => {
                self.tabs.replace(id, tab);
                self.tabs.activate(index);
            }
            None => self.tabs.push(tab),
        }
    }

    /// Puts the focus in the command palette, its results open: in the title bar, in every
    /// window.
    pub fn focus_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.update(cx, |palette, cx| palette.focus(window, cx));
    }

    /// Adds a connection: the settings open on the Connections, the form over them.
    pub fn add_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(Section::Connections, window, cx);
        add_connection(&self.connections, window, cx);
    }

    /// Opens the settings on the page of `section`.
    fn open_settings(&self, section: Section, window: &mut Window, cx: &mut App) {
        (self.open_page)(SettingsPage::Section(section), window, cx);
    }

    /// The bridge to the engine: what the views read.
    #[must_use]
    pub fn bridge(&self) -> &Entity<Bridge> {
        &self.bridge
    }

    /// The inbox's list.
    #[must_use]
    pub fn inbox(&self) -> &Entity<InboxView> {
        &self.inbox
    }

    /// The Agents place's list.
    #[must_use]
    pub fn sessions(&self) -> &Entity<SessionsView> {
        &self.sessions
    }

    /// The Views place's list.
    #[must_use]
    pub fn views(&self) -> &Entity<ViewsPanel> {
        &self.views
    }

    /// The page of the active tab, when it shows a view.
    #[must_use]
    pub fn active_view(&self) -> Option<&Entity<ViewPage>> {
        match self.tabs.active() {
            Some(OpenTab::View(tab)) => Some(&tab.page),
            _ => None,
        }
    }

    /// Opens view `id` in a tab, or brings its tab forward when it is open.
    pub fn open_view(&mut self, id: ViewId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.find(|tab| tab.view() == Some(&id)) {
            self.activate(index, window, cx);
            return;
        }
        self.load_view(id, window, cx);
    }

    /// Makes the page of view `id`, in its tab, once the views are read.
    fn load_view(&mut self, id: ViewId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.bridge.read(cx).views().read(cx).get(&id).cloned() else {
            return;
        };
        let sources: Vec<SourceIdentity> = self.setup.kinds.iter().map(|kind| kind.identity()).collect();
        let (open, start) = (cx.entity().downgrade(), cx.entity().downgrade());
        let on_open: ItemHandler = Rc::new(move |key, window, cx| {
            let _ = open.update(cx, |shell, cx| shell.open_item(key.clone(), window, cx));
        });
        let on_start: ItemHandler = Rc::new(move |key, window, cx| {
            let _ = start.update(cx, |shell, cx| shell.start_from_view(key, window, cx));
        });
        let bridge = self.bridge.clone();
        let page = cx.new(|cx| ViewPage::new(bridge, &info, sources, on_open, on_start, window, cx));
        // Its tab shows the page as it is now: what it keeps, its preview.
        let observe = cx.observe(&page, |_, _, cx| cx.notify());
        let starts = cx.subscribe_in(&page, window, |shell, _, StartWith(items), window, cx| {
            shell.open_draft(items.clone(), window, cx);
        });
        self.put(OpenTab::View(ViewTab {
            id,
            page,
            _page: [observe, starts],
        }));
        self.follow_active(cx);
    }

    /// The views listed changed: a view just stored opens; one no longer there (deleted, its feed
    /// removed or hidden) takes its tab with it.
    fn follow_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.bridge.read(cx).views().clone();
        if !list.read(cx).loaded() {
            return;
        }
        if let Some(id) = self.pending_view.take() {
            if list.read(cx).get(&id).is_some() {
                self.open_view(id, window, cx);
            } else {
                self.pending_view = Some(id);
            }
        }
        let gone: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| match tab.view() {
                Some(id) if list.read(cx).get(id).is_none() => Some(index),
                _ => None,
            })
            .collect();
        self.close_with(window, cx, |tabs| {
            gone.into_iter().rev().filter_map(|index| tabs.close(index)).count() > 0
        });
    }

    /// Makes a view in the dialog, filled in as `start` says when given; or edits view
    /// `editing` of the user's. Once stored, it opens in its tab.
    pub fn view_form(
        &mut self,
        editing: Option<i64>,
        start: Option<ViewDefinition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = Arc::clone(self.bridge.read(cx).engine());
        let places = self.views.read(cx).places(cx);
        let shell = cx.entity().downgrade();
        let done: FormDone = Rc::new(move |id, window, cx| {
            let _ = shell.update(cx, |shell, cx| {
                if shell.bridge.read(cx).views().read(cx).get(&id).is_some() && editing.is_none() {
                    shell.open_view(id, window, cx);
                } else if editing.is_none() {
                    shell.pending_view = Some(id);
                }
            });
        });
        let opening = FormOpening {
            places,
            editing,
            start,
            done,
        };
        open_view_form(&engine, &self.setup, opening, window, cx);
    }

    /// A new view filled in as view `info` is, under another name: a view of the user's as it
    /// is; a built-in one's query; a board's feed, as a board.
    fn duplicate_view(&mut self, info: &ViewInfo, window: &mut Window, cx: &mut Context<Self>) {
        let name = rust_i18n::t!("views.copy_name", name = crate::pages::views::name(info)).into_owned();
        let places = self.views.read(cx).places(cx);
        let place = places
            .first()
            .cloned()
            .unwrap_or_else(|| text("views.form.default_place").to_string());
        let start = match (&info.id, &info.saved) {
            (_, Some(saved)) => ViewDefinition { name, ..saved.clone() },
            (ViewId::List(feed) | ViewId::Board(feed), None) => ViewDefinition {
                name,
                place,
                query: ViewQuery {
                    feeds: vec![feed.clone()],
                    ..ViewQuery::default()
                },
                group_by: GroupBy::State,
                display: if matches!(info.id, ViewId::Board(_)) {
                    Display::Board
                } else {
                    Display::List
                },
            },
            (id, None) => ViewDefinition {
                name,
                place,
                query: ViewQuery {
                    reasons: id.reason().into_iter().collect(),
                    // As the built-in views keep: open, draft, or not known yet.
                    states: vec![ItemState::Open, ItemState::Draft, ItemState::Unknown],
                    ..ViewQuery::default()
                },
                group_by: GroupBy::State,
                display: Display::List,
            },
        };
        self.view_form(None, Some(start), window, cx);
    }

    /// Deletes view `id` of the user's, once the user confirms; its tab goes with it.
    fn delete_view(&mut self, id: i64, name: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let engine = Arc::clone(self.bridge.read(cx).engine());
        open_alert_dialog(window, cx, move |_, _| {
            let engine = Arc::clone(&engine);
            AlertDialog::new(
                rust_i18n::t!("views.delete.title", name = name.clone()).into_owned(),
                text("views.delete.description"),
                text("views.delete.confirm"),
                text("action.cancel"),
            )
            .destructive()
            .on_confirm(move |window, cx| {
                let deleting = engine.delete_view(id);
                // One-shot: the list follows the engine; only a failure is told, where the user is.
                #[allow(
                    clippy::disallowed_methods,
                    reason = "one-shot engine call; its result shows through the bridge"
                )]
                window
                    .spawn(cx, async move |cx| {
                        if let Err(error) = deleting.await {
                            tracing::warn!("cannot delete view {id}: {error}");
                            let _ = cx.update(|window, cx| {
                                push_notification(
                                    window,
                                    cx,
                                    Notification::new(AlertVariant::Destructive, text("views.delete.failed")),
                                );
                            });
                        }
                    })
                    .detach();
            })
        });
    }

    /// "Start a session" on item `key` in a view: its tab opens, its composer ready for the
    /// first message (the conversation about it, when there is one already).
    fn start_from_view(&mut self, key: &ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        self.open_item(key.clone(), window, cx);
        let input = self
            .item_tab(key)
            .filter(|tab| tab.conversation.is_none())
            .map(|tab| tab.start.composer.read(cx).input().clone());
        if let Some(input) = input {
            let focus = input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// Opens `to` in a tab (or brings its tab forward) and gives the focus of its composer, where
    /// its conversation starts or its conversation's, or its review's, for the opener to hand it the keys
    /// (the palette, as it closes: [`SearchListState::dismiss_to`](gargouille_ui::SearchListState::dismiss_to)).
    pub(crate) fn open_item_for_keys(
        &mut self,
        to: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<FocusHandle> {
        self.open_item(to, window, cx);
        // In front now: its own tab, or the tab of the session that covers it.
        let composer = match self.tabs.active()? {
            OpenTab::Item(tab) => match &tab.conversation {
                Some(conversation) => conversation.panel.read(cx).composer().clone(),
                None => tab.start.composer.clone(),
            },
            OpenTab::Session(tab) => tab.conversation.panel.read(cx).composer().clone(),
            // Its link points at the code.
            OpenTab::Review(tab) => return Some(tab.page.focus_handle(cx)),
            OpenTab::Draft(_) | OpenTab::View(_) | OpenTab::Waiting(_) => return None,
        };
        Some(composer.read(cx).input().read(cx).focus_handle(cx))
    }

    /// The conversation of session `key`, when a tab shows it.
    fn conversation_of(&self, key: SessionKey) -> Option<&Conversation> {
        self.tabs
            .iter()
            .filter_map(OpenTab::conversation)
            .find(|conversation| conversation.key == key)
    }

    /// The panel of session `key`, when a tab shows it: its own, or its item's.
    #[must_use]
    pub fn session_panel(&self, key: SessionKey) -> Option<&Entity<SessionPanel>> {
        self.conversation_of(key).map(|conversation| &conversation.panel)
    }

    /// The details of session `key`, when a tab shows it.
    #[must_use]
    pub fn session_details(&self, key: SessionKey) -> Option<&Entity<SessionDetails>> {
        self.conversation_of(key).map(|conversation| &conversation.details)
    }

    /// The review of `key` (a pull or merge request), when a tab shows it.
    #[must_use]
    pub fn review(&self, key: &ItemKey) -> Option<&Entity<ReviewPage>> {
        self.tabs.iter().find_map(|tab| match tab {
            OpenTab::Review(tab) if tab.key == *key => Some(&tab.page),
            _ => None,
        })
    }

    /// The session the active tab shows, if it shows one: a session's tab, an item's.
    #[must_use]
    pub fn active_session(&self) -> Option<SessionKey> {
        self.tabs.active().and_then(OpenTab::session)
    }

    /// The session the active tab shows, for what acts on the session (linking an item from its
    /// menu): with the items the tab lists by what it is about (its item and those it links, or
    /// the item its session is about), which are in it without a link.
    #[must_use]
    pub fn active_conversation(&self, cx: &App) -> Option<ActiveConversation> {
        let (first, conversation) = match self.tabs.active()? {
            OpenTab::Item(tab) => {
                // No session, no work: what it lists is read only for one.
                let conversation = tab.conversation.as_ref()?;
                (Self::item_first(&tab.key, &tab.model, cx), conversation)
            }
            OpenTab::Session(tab) => (Self::session_first(tab), &tab.conversation),
            OpenTab::Draft(_) | OpenTab::View(_) | OpenTab::Review(_) | OpenTab::Waiting(_) => {
                return None;
            }
        };
        Some(ActiveConversation {
            key: conversation.key,
            model: conversation.model.clone(),
            own: first.into_iter().map(|listed| listed.key).collect(),
        })
    }

    /// The draft the active tab shows, if it shows one.
    #[must_use]
    pub fn active_draft(&self) -> Option<&Entity<DraftPanel>> {
        match self.tabs.active() {
            Some(OpenTab::Draft(tab)) => Some(&tab.panel),
            _ => None,
        }
    }

    /// The place shown.
    #[must_use]
    pub fn place(&self) -> Place {
        self.place
    }

    /// Goes to `place`, as the rail or a shortcut does: its list, shown if it was collapsed.
    pub fn go_to(&mut self, place: Place, window: &Window, cx: &mut Context<Self>) {
        self.show_list(window, cx);
        self.show(place, cx);
    }

    /// Puts the focus in the inbox's search, its text selected: its list shown if it was
    /// collapsed (#809).
    pub fn search_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_list(window, cx);
        self.inbox.update(cx, |inbox, cx| inbox.focus_search(window, cx));
    }

    /// Shows the place's list if it was collapsed. Left out of a window too narrow for it beside
    /// a page and its margin, it stays so, the page keeping its room; its place is selected and
    /// the status bar says why it is hidden.
    pub fn show_list(&mut self, window: &Window, cx: &mut Context<Self>) {
        SidePanelCollapsed::set(false, cx);
        let wanted = self.list(window, cx) == List::LeftOut;
        if self.list_wanted != wanted {
            self.list_wanted = wanted;
            cx.notify();
        }
    }

    /// Hides the place's list if it is shown (or wanted in a narrow window), shows it if not.
    pub fn toggle_list(&mut self, window: &Window, cx: &mut Context<Self>) {
        let list = self.list(window, cx);
        if list == List::Shown || (list == List::LeftOut && self.list_wanted) {
            self.list_wanted = false;
            SidePanelCollapsed::set(true, cx);
            cx.notify();
        } else {
            self.show_list(window, cx);
        }
    }

    /// Where the place's list is: shown, collapsed, or left out of a window too narrow for it
    /// beside a page and its margin.
    fn list(&self, window: &Window, cx: &App) -> List {
        let margin = self
            .tabs
            .active()
            .is_some_and(|tab| matches!(tab, OpenTab::Item(_) | OpenTab::Session(_)));
        if SidePanelCollapsed::get(cx) {
            List::Collapsed
        } else if margin && !list_fits(window, cx) {
            List::LeftOut
        } else {
            List::Shown
        }
    }

    /// Shows `place`: its list (collapsed, it stays so); the tabs stay.
    pub fn show(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            cx.notify();
        }
    }

    /// An item's panel, for the margin, placed as `placement` says (an item tab's own under its
    /// links). A click on its reference, when its header shows it, opens it in its tab.
    fn item_panel(
        &self,
        model: Entity<ItemModel>,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ItemPanel> {
        let source = self.source(model.read(cx).key());
        let bridge = self.bridge.clone();
        let (open, review, settings, stacked) = (
            cx.entity().downgrade(),
            cx.entity().downgrade(),
            cx.entity().downgrade(),
            cx.entity().downgrade(),
        );
        let panel = cx.new(|cx| {
            ItemPanel::new(bridge, model, source, window, cx)
                .placed(placement)
                .on_brief_settings(move |window, cx| {
                    let _ = settings.update(cx, |shell, cx| {
                        shell.open_settings(Section::Providers, window, cx);
                    });
                })
                .on_reference(move |key, window, cx| {
                    let _ = open.update(cx, |shell, cx| shell.open_item(key.clone(), window, cx));
                })
                .on_review(move |key, window, cx| {
                    let _ = review.update(cx, |shell, cx| shell.open_review(key.clone(), window, cx));
                })
                .on_stacked(move |key, window, cx| {
                    let _ = stacked.update(cx, |shell, cx| {
                        shell.choose(key.clone(), window, cx);
                        // The strip over it takes the place of the list it was chosen in.
                        window.focus(&shell.strip, cx);
                    });
                })
        });
        cx.subscribe_in(&panel, window, |shell, _, OnTheCode(link), window, cx| {
            shell.open_review(link.clone(), window, cx);
        })
        .detach();
        panel
    }

    /// Opens the review of `to` (a pull or merge request) in a tab, or brings its tab forward, at
    /// what its link points at there.
    pub fn open_review(&mut self, to: impl Into<Destination>, window: &mut Window, cx: &mut Context<Self>) {
        let Destination { item, link } = to.into();
        if let Some(index) = self
            .tabs
            .find(|tab| matches!(tab, OpenTab::Review(tab) if tab.key == item))
        {
            self.activate(index, window, cx);
        } else {
            self.load_review(item.clone(), window, cx);
        }
        // The page keeps what is pointed at in it, and forgets it when it alone is asked for.
        if let Some(page) = self.review(&item).cloned() {
            page.update(cx, |page, cx| page.point_at(link.as_ref(), window, cx));
        }
    }

    /// Opens the review of `to` when its link points at the code of a change; whether it does.
    fn open_on_the_code(&mut self, to: &Destination, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let on_the_code = self.is_on_the_code(to, cx);
        if on_the_code {
            self.opened_lately(&to.item, cx);
            self.open_review(to.clone(), window, cx);
        }
        on_the_code
    }

    /// Whether what the link of `to` points at is its review's to show: the files, a commit, a
    /// comment on the code. One that may be on the code or not is so when the conversation or the
    /// review read already says it; otherwise it is the conversation's to find first (its panel
    /// gives it to the review then, [`OnTheCode`]). What is no change has no review.
    fn is_on_the_code(&self, to: &Destination, cx: &App) -> bool {
        let Some(target) = to.link.as_ref().and_then(|link| link.target.as_ref()) else {
            return false;
        };
        if !matches!(to.item.item(), ItemRef::Change(_)) {
            return false;
        }
        match target {
            LinkTarget::CodeComment(_)
            | LinkTarget::Files
            | LinkTarget::File(_)
            | LinkTarget::Commit(_)
            | LinkTarget::Commits => true,
            LinkTarget::Comment(id) => {
                let model = self.bridge.read(cx).item_model(&to.item);
                model
                    .and_then(|model| crate::parts::item::is_on_code(model.read(cx).view()?, id))
                    .unwrap_or_else(|| self.review(&to.item).is_some_and(|page| page.read(cx).has_comment(id)))
            }
            LinkTarget::Review(_) => false,
        }
    }

    /// Makes the review of `key`, in its tab.
    fn load_review(&mut self, key: ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        let bridge = self.bridge.clone();
        let shown = key.clone();
        let page = cx.new(|cx| ReviewPage::new(&bridge, shown, window, cx));
        let observe = cx.observe(&page, |_, _, cx| cx.notify());
        let sends = cx.subscribe_in(&page, window, |shell, _, review: &SendToAgent, window, cx| {
            shell.send_to_agent(review.clone(), window, cx);
        });
        self.put(OpenTab::Review(ReviewTab {
            key,
            page,
            _page: observe,
            _sends: sends,
        }));
        self.follow_active(cx);
    }

    /// The name of agent `chosen` when it is configured, otherwise of the default one; none until
    /// the agents are read.
    fn start_agent_name(&self, chosen: Option<&str>, cx: &App) -> Option<SharedString> {
        let list = self.bridge.read(cx).sessions().read(cx);
        list.agent_for(chosen).map(|agent| agent.name.clone().into())
    }

    /// The placeholder of item `key`'s start, the agent `chosen` (or the default one) named.
    fn start_placeholder(&self, key: &ItemKey, chosen: Option<&str>, cx: &App) -> SharedString {
        match self.start_agent_name(chosen, cx) {
            Some(agent) => {
                let item = self.bridge.read(cx).engine().reference(key);
                rust_i18n::t!("session.composer.placeholder_about", agent = agent, item = item)
                    .into_owned()
                    .into()
            }
            None => text("session.composer.placeholder_unknown"),
        }
    }

    /// Names in item `key`'s start placeholder the agent its session starts with, as known now:
    /// once the agents are read, when the user chooses another.
    fn refresh_start_placeholder(&mut self, key: &ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chosen) = self
            .item_tab(key)
            .map(|tab| tab.start.session.read(cx).agent().map(str::to_owned))
        else {
            return;
        };
        let placeholder = self.start_placeholder(key, chosen.as_deref(), cx);
        let Some(tab) = self.item_tab(key) else { return };
        let input = tab.start.composer.read(cx).input().clone();
        input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
    }

    /// Opens `to` where it leads: an item a session covers without being about it (started
    /// with it among others, linked to it) leads to that session, the latest, where it shows,
    /// the item chosen in its margin (#947); otherwise its tab ([`Shell::open_item_tab`]). Its
    /// tab showing a conversation already, that tab. Wherever that is, its panel shows what its
    /// link points at; what is on the code, its review does.
    pub fn open_item(&mut self, to: impl Into<Destination>, window: &mut Window, cx: &mut Context<Self>) {
        let to = to.into();
        if self.open_on_the_code(&to, window, cx) {
            return;
        }
        let talking = self.item_tab(&to.item).is_some_and(|tab| tab.conversation.is_some());
        let covering = if talking { None } else { self.covering(&to.item, cx) };
        let Some(session) = covering else {
            self.open_item_tab(to, window, cx);
            return;
        };
        self.opened_lately(&to.item, cx);
        self.show_session(session, window, cx);
        self.choose(to, window, cx);
    }

    /// Keeps `key` as opened lately, first among the palette's items with nothing typed
    /// (one-shot): unless the tab in front shows it already.
    fn opened_lately(&self, key: &ItemKey, cx: &App) {
        if self.tabs.active().and_then(OpenTab::shown_item) != Some(key) {
            drop(self.bridge.read(cx).engine().item_opened(key.clone()));
        }
    }

    /// Opens `to` in its own tab, or brings its tab forward when it is open: what asks for its
    /// tab (its menu's "Open", its row's tab in a margin). Its conversation shows in the
    /// reading column: the latest session about it, or where one starts. It is kept as opened
    /// lately. A link to the code opens its review instead.
    pub fn open_item_tab(&mut self, to: impl Into<Destination>, window: &mut Window, cx: &mut Context<Self>) {
        let to = to.into();
        if self.open_on_the_code(&to, window, cx) {
            return;
        }
        self.opened_lately(&to.item, cx);
        if let Some(index) = self.tabs.find(|tab| tab.item() == Some(&to.item)) {
            self.activate(index, window, cx);
        } else {
            self.load_item(to.item.clone(), window, cx);
        }
        // The item itself, not a linked one chosen in its margin before.
        self.choose(to, window, cx);
    }

    /// The kind and state of `key`, as the inbox says, when it lists it.
    fn listed(&self, key: &ItemKey, cx: &App) -> Option<(ItemType, ItemState)> {
        let inbox = self.inbox.read(cx).live_query().read(cx);
        inbox
            .rows()
            .iter()
            .find(|row| row.key == *key)
            .map(|row| (row.item_type, row.state))
    }

    /// Reads item `key` and makes its page, in its tab.
    fn load_item(&mut self, key: ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.bridge.update(cx, |bridge, cx| bridge.open(key.clone(), cx));
        let panel = self.item_panel(model.clone(), Placement::Own, window, cx);
        let known = self.listed(&key, cx);
        let placeholder = self.start_placeholder(&key, None, cx);
        let composer = cx.new(|cx| ComposerState::new(placeholder, window, cx));
        let send = {
            let key = key.clone();
            cx.subscribe_in(&composer, window, move |shell, _, event: &ComposerEvent, window, cx| {
                match event {
                    ComposerEvent::Send(prompt) => shell.start_about(&key, prompt.clone(), window, cx),
                    // Its composer never shows Stop: its start's card does.
                    ComposerEvent::Stop | ComposerEvent::Attach(_) => {}
                }
            })
        };
        let about = self.item_about(&key, cx);
        let (bridge, folders) = (self.bridge.clone(), self.folders.clone());
        let session = cx.new(|cx| SessionStart::new(&bridge, folders, about, window, cx));
        let started = {
            let key = key.clone();
            cx.subscribe_in(&session, window, move |shell, _, event: &StartEvent, window, cx| {
                match event {
                    StartEvent::Started => shell.item_session_started(&key, window, cx),
                    StartEvent::Returned => shell.item_message_returned(&key, window, cx),
                    StartEvent::Agent => shell.refresh_start_placeholder(&key, window, cx),
                    StartEvent::AgentsSettings => shell.open_settings(Section::Agents, window, cx),
                }
                cx.notify();
            })
        };
        // Where it runs says which repository the bare references written are in.
        let home = session.read(cx).home([&key], cx);
        composer.update(cx, |composer, _| composer.set_home(home));
        let shown_start = {
            let (key, composer) = (key.clone(), composer.clone());
            cx.observe(&session, move |_, session, cx| {
                let home = session.read(cx).home([&key], cx);
                composer.update(cx, |composer, _| composer.set_home(home));
                cx.notify();
            })
        };
        // Its tab shows the item as it is now; where a session about it runs follows once it is
        // read (its connection).
        let observe = {
            let key = key.clone();
            cx.observe(&model, move |shell, _, cx| {
                let about = shell.item_about(&key, cx);
                if let Some(tab) = shell.item_tab(&key) {
                    let session = tab.start.session.clone();
                    session.update(cx, |session, cx| session.about(about, cx));
                }
                cx.notify();
            })
        };
        // A session about it, once there is one, shows in its column; the agents, once read, are
        // named where it starts.
        let sessions = {
            let (list, key) = (self.bridge.read(cx).sessions().clone(), key.clone());
            cx.observe_in(&list, window, move |shell, _, window, cx| {
                shell.refresh_start_placeholder(&key, window, cx);
                shell.show_latest(&key, window, cx);
            })
        };
        let shown = key.clone();
        self.put(OpenTab::Item(Box::new(ItemTab {
            key,
            model,
            panel,
            known,
            conversation: None,
            start: Start {
                composer,
                left_out: Vec::new(),
                session,
                sending: None,
                _subscriptions: [send, started, shown_start],
            },
            page: Page::default(),
            _model: observe,
            _sessions: sessions,
        })));
        self.show_latest(&shown, window, cx);
        self.follow_active(cx);
    }

    /// The tab of item `key`, when it is open.
    fn item_tab(&mut self, key: &ItemKey) -> Option<&mut ItemTab> {
        self.tabs.iter_mut().find_map(|tab| match tab {
            OpenTab::Item(tab) if &tab.key == key => Some(tab.as_mut()),
            _ => None,
        })
    }

    /// The session item `key` leads to without a tab of its own: the latest linked to it, when
    /// none is about it (a session about it shows in its tab).
    fn covering(&self, key: &ItemKey, cx: &App) -> Option<SessionKey> {
        let sessions = self.bridge.read(cx).sessions().read(cx);
        if sessions.latest_about(key).is_some() {
            return None;
        }
        sessions.latest_linking(key)
    }

    /// Shows in item `key`'s tab the latest session about it, when it shows none.
    fn show_latest(&mut self, key: &ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        let latest = self.bridge.read(cx).sessions().read(cx).latest_about(key);
        let Some(latest) = latest else { return };
        let free = self.item_tab(key).is_some_and(|tab| tab.conversation.is_none());
        if free {
            let conversation = self.conversation(latest, None, window, cx);
            if let Some(tab) = self.item_tab(key) {
                tab.show(conversation, cx);
            }
            cx.notify();
        }
    }

    /// The user wrote the first message about item `key`: the session about it starts as its
    /// start says (the agent, where it runs), then the message goes, with the items the agent
    /// reads.
    fn start_about(&mut self, key: &ItemKey, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        self.start_item_session(key, First::Written(prompt), window, cx);
    }

    /// What a session about item `key` knows of its repository ([`item_about`]): not read
    /// yet, none Gargouille's git reaches, or its connection's repository.
    fn item_about(&self, key: &ItemKey, cx: &App) -> ItemAbout {
        let bridge = self.bridge.read(cx);
        let connection = bridge
            .item_model(key)
            .and_then(|model| model.read(cx).view().map(|view| view.row.item.connection.clone()));
        let engine = bridge.engine();
        item_about(key, connection.as_deref(), |connection| {
            engine.reaches_with_git(connection)
        })
    }

    /// Starts the session about item `key` with its tab's start ([`SessionStart`], as a
    /// draft's): `first`, what was written or review comments, with the items the agent reads.
    /// What was written leaves its field for the chat while it starts. Once it started, its tab
    /// shows it ([`Shell::item_session_started`]); failed or stopped, what was written is back
    /// ([`Shell::item_message_returned`]). Its tab closed meanwhile, it leaves nothing.
    fn start_item_session(&mut self, key: &ItemKey, first: First, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = self.first_items(key, cx);
        let message = match &first {
            First::Written(prompt) => {
                for item in &prompt.items {
                    if !items.contains(item) {
                        items.push(item.clone());
                    }
                }
                FirstMessage {
                    text: prompt.text.clone(),
                    attachments: Vec::new(),
                    items,
                    review: None,
                }
            }
            First::Review(review) => FirstMessage {
                items,
                review: Some(FirstReview {
                    item: review.item.clone(),
                    comments: review.comments.clone(),
                    files: review.files.clone(),
                }),
                ..FirstMessage::default()
            },
        };
        let options = StartOptions {
            about: Some(SessionAbout::Item(key.clone())),
            ..StartOptions::default()
        };
        let Some(tab) = self.item_tab(key) else { return };
        let session = tab.start.session.clone();
        // One first message: another while one starts is refused there, said why.
        if !session.read(cx).busy() {
            if let First::Written(prompt) = &first {
                let composer = tab.start.composer.clone();
                composer.update(cx, |composer, cx| composer.accept(prompt, window, cx));
            }
            tab.start.sending = Some(first);
        }
        session.update(cx, |session, cx| session.start(message, options, window, cx));
    }

    /// The session item `key`'s start did not start: what was written is back in its field, before
    /// what was written meanwhile.
    fn item_message_returned(&mut self, key: &ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.item_tab(key) else { return };
        let (composer, session) = (tab.start.composer.clone(), tab.start.session.clone());
        if let Some(First::Written(prompt)) = tab.start.sending.take() {
            composer.update(cx, |composer, cx| composer.restore(&prompt, window, cx));
        }
        SessionStart::leave_stop(&session, &composer, window, cx);
        cx.notify();
    }

    /// The session item `key`'s start started: shown in its tab, its first turn followed. Its tab
    /// showing another session about it meanwhile, it opens in a tab of its own.
    fn item_session_started(&mut self, key: &ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.item_tab(key) else { return };
        let Some(started) = tab.start.session.update(cx, |session, _| session.take_started()) else {
            return;
        };
        tab.start.sending = None;
        let written = tab.start.composer.clone();
        let start = tab.start.session.clone();
        SessionStart::leave_stop(&start, &written, window, cx);
        let (session, turn) = started.started.keep();
        let shown = StartedSession {
            key: session,
            agent: started.agent,
            about: Some(key.clone()),
        };
        let free = self.item_tab(key).is_some_and(|tab| tab.conversation.is_none());
        if free {
            let conversation = self.conversation(session, Some(shown), window, cx);
            conversation
                .panel
                .update(cx, |panel, cx| panel.follow_turn(turn, window, cx));
            let to = conversation.panel.read(cx).composer().clone();
            if let Some(tab) = self.item_tab(key) {
                tab.show(conversation, cx);
            }
            written_meanwhile(&written, &to, window, cx);
        } else {
            self.open_tab_of(session, Some(shown), window, cx);
            if let Some(panel) = self.session_panel(session).cloned() {
                panel.update(cx, |panel, cx| panel.follow_turn(turn, window, cx));
            }
        }
        cx.notify();
    }

    /// The user picked suggestion `prompt` about item `key`: it is written in the field, before
    /// what the user wrote there, and goes as a message written there does.
    fn start_with_suggestion(&mut self, key: &ItemKey, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.item_tab(key) else { return };
        let composer = tab.start.composer.clone();
        composer.update(cx, |composer, cx| composer.restore(&prompt, window, cx));
        self.start_about(key, prompt, window, cx);
    }

    /// Leaves `item` out of what the agent reads about item `key`, or puts it back.
    fn leave_out(&mut self, key: &ItemKey, item: ItemKey, cx: &mut Context<Self>) {
        if let Some(tab) = self.item_tab(key) {
            tab.start.left_out.push(item);
            cx.notify();
        }
    }

    /// The items the agent reads about the item of `tab`: the item, the items it links; those
    /// the user left out are not.
    fn reads(tab: &ItemTab, cx: &App) -> Vec<ItemKey> {
        let linked = tab.model.read(cx).view().map_or_default(crate::parts::item::links);
        reads_of(&tab.key, linked, &tab.start.left_out)
    }

    /// The items a first message about item `key` gives the agent: those its tab says it reads
    /// ([`Shell::reads`]), or, its tab closed, the item and the items it links.
    fn first_items(&self, key: &ItemKey, cx: &App) -> Vec<ItemKey> {
        let tab = self.tabs.iter().find_map(|tab| match tab {
            OpenTab::Item(tab) if &tab.key == key => Some(tab.as_ref()),
            _ => None,
        });
        if let Some(tab) = tab {
            return Self::reads(tab, cx);
        }
        let model = self.bridge.read(cx).item_model(key);
        let linked = model.map_or_default(|model| model.read(cx).view().map_or_default(crate::parts::item::links));
        reads_of(key, linked, &[])
    }

    /// Opens a new session's draft in a tab, at once ([`DraftPanel`]): with the default agent, its
    /// agent reading `items` (chosen together in a list, say) with its first message, which
    /// starts it in a new scratch folder under the root Settings names. Nothing exists until
    /// then; closed before, it leaves nothing.
    pub fn open_draft(&mut self, items: Vec<ItemKey>, window: &mut Window, cx: &mut Context<Self>) {
        // An untouched draft about nothing is brought forward rather than another opened.
        let untouched = items.is_empty().then(|| {
            self.tabs
                .find(|tab| matches!(tab, OpenTab::Draft(draft) if draft.panel.read(cx).untouched(cx)))
        });
        if let Some(index) = untouched.flatten() {
            self.activate(index, window, cx);
            self.focus_draft(window, cx);
            return;
        }
        let (bridge, folders) = (self.bridge.clone(), self.folders.clone());
        let panel = cx.new(|cx| DraftPanel::new(&bridge, folders, items, window, cx));
        let events = cx.subscribe_in(
            &panel,
            window,
            |shell, panel, event: &DraftEvent, window, cx| match event {
                DraftEvent::Started => shell.draft_started(panel, window, cx),
                DraftEvent::AgentsSettings => shell.open_settings(Section::Agents, window, cx),
            },
        );
        let shown = cx.observe(&panel, |_, _, cx| cx.notify());
        self.tabs.push(OpenTab::Draft(DraftTab {
            panel,
            _subscriptions: [events, shown],
        }));
        self.follow_active(cx);
        self.focus_draft(window, cx);
    }

    /// Gives the focus to the field of the draft the active tab shows: what is written next is
    /// its message.
    fn focus_draft(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenTab::Draft(draft)) = self.tabs.active() else {
            return;
        };
        let focus = draft
            .panel
            .read(cx)
            .composer()
            .read(cx)
            .input()
            .read(cx)
            .focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// The first message of the draft `panel` started its session: its tab shows the session,
    /// in its place, its first turn followed.
    fn draft_started(&mut self, panel: &Entity<DraftPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(started) = panel.update(cx, |panel, _| panel.take_started()) else {
            return;
        };
        let index = self
            .tabs
            .find(|tab| matches!(tab, OpenTab::Draft(draft) if &draft.panel == panel));
        // Its tab closed meanwhile: the session, not kept, goes.
        let Some(id) = index.and_then(|index| self.tabs.id(index)) else {
            return;
        };
        let (key, turn) = started.started.keep();
        let session = StartedSession {
            key,
            agent: started.agent,
            about: None,
        };
        let conversation = self.conversation(key, Some(session), window, cx);
        conversation
            .panel
            .update(cx, |panel, cx| panel.follow_turn(turn, window, cx));
        let attached = panel.update(cx, DraftPanel::take_attachments);
        conversation
            .panel
            .update(cx, |panel, cx| panel.attach_pending(attached, cx));
        let (from, to) = (
            panel.read(cx).composer().clone(),
            conversation.panel.read(cx).composer().clone(),
        );
        self.tabs.replace(
            id,
            OpenTab::Session(Box::new(SessionTab {
                conversation,
                home: None,
                page: Page::default(),
            })),
        );
        // The list follows only the tab the user looks at: one in the background does not move it.
        if index == self.tabs.active_index() {
            self.show(Place::Agents, cx);
        }
        self.follow_active(cx);
        written_meanwhile(&from, &to, window, cx);
    }

    /// Review comments picked to give the agent of the item's session: into its session (one
    /// per item: the latest about it), its tab brought forward; without one, the item's tab
    /// comes forward and a session starts as its start says (its repository preselected), the
    /// comments its first message.
    pub fn send_to_agent(&mut self, review: SendToAgent, window: &mut Window, cx: &mut Context<Self>) {
        let latest = self.bridge.read(cx).sessions().read(cx).latest_about(&review.item);
        if let Some(session) = latest {
            self.show_session(session, window, cx);
            self.send_review(session, review, window, cx);
        } else {
            // Its item's tab, where a session about it starts as it says (its repository
            // preselected): the comments are its first message.
            let item = review.item.clone();
            self.open_item_tab(item.clone(), window, cx);
            self.start_item_session(&item, First::Review(review), window, cx);
        }
    }

    /// Sends `review`'s comments to session `session`'s agent, through its tab's panel (as its
    /// composer would: once a prompt may go).
    fn send_review(&mut self, session: SessionKey, review: SendToAgent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.session_panel(session).cloned() else {
            tracing::warn!(%session, "no tab shows the session the review comments go to");
            return;
        };
        let engine = Arc::clone(self.bridge.read(cx).engine());
        let prompt = engine.review_prompt(session, review.item, review.comments, review.files);
        panel.update(cx, |panel, cx| panel.send_when_ready(prompt, window, cx));
    }

    /// Opens session `key` in a tab, or brings forward the tab showing it.
    pub fn open_session(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab_of(key, None, window, cx);
    }

    /// Opens session `key`, which asks the user something: the tab showing it, or its item's
    /// tab when it is about one and that tab shows it (or nothing yet, or would: the latest
    /// session about the item); otherwise its own tab, the item in the margin.
    pub fn open_asking(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        self.show_session(key, window, cx);
    }

    /// Shows session `key` where it shows: the tab showing it, or its item's tab when it is
    /// about one and that tab shows it (or nothing yet, or would: the latest session about the
    /// item); otherwise its own tab, the item in the margin.
    fn show_session(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.find(|tab| tab.session() == Some(key)).is_some() {
            self.open_session(key, window, cx);
            return;
        }
        let item = {
            let sessions = self.bridge.read(cx).sessions().read(cx);
            let about = sessions
                .rows()
                .iter()
                .find(|row| row.key == key)
                .and_then(|row| row.about.clone());
            about.filter(|item| {
                let latest = sessions.latest_about(item);
                let showing = self.tabs.iter().find_map(|tab| match tab {
                    OpenTab::Item(tab) if &tab.key == item => Some(tab.conversation.as_ref().map(|shown| shown.key)),
                    _ => None,
                });
                match showing {
                    Some(showing) => showing.is_none(),
                    None => latest == Some(key),
                }
            })
        };
        let Some(item) = item else {
            self.open_session(key, window, cx);
            return;
        };
        self.open_item_tab(item.clone(), window, cx);
        if self.item_tab(&item).is_some_and(|tab| tab.conversation.is_none()) {
            let conversation = self.conversation(key, None, window, cx);
            if let Some(tab) = self.item_tab(&item) {
                tab.show(conversation, cx);
            }
            self.follow_active(cx);
        }
    }

    /// Session `key`'s conversation, for a tab (`started` just now, when it was).
    fn conversation(
        &mut self,
        key: SessionKey,
        started: Option<StartedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Conversation {
        let model = self.bridge.update(cx, |bridge, cx| bridge.open_session(key, cx));
        // Just started: its agent and item are known before the session is read.
        let (agent, about) = match started {
            Some(started) => (started.agent, started.about),
            None => (self.agent_name(&model, cx), None),
        };
        let bridge = self.bridge.clone();
        let panel = {
            let model = model.clone();
            cx.new(|cx| SessionPanel::new(&bridge, model, agent, about, window, cx))
        };
        let details = {
            let (engine, model) = (Arc::clone(self.bridge.read(cx).engine()), model.clone());
            cx.new(|cx| SessionDetails::new(engine, model, cx))
        };
        let opens = [
            cx.subscribe_in(&panel, window, |shell, _, OpenSession(key), window, cx| {
                shell.open_session(*key, window, cx);
            }),
            cx.subscribe_in(&details, window, |shell, _, OpenSession(key), window, cx| {
                shell.open_session(*key, window, cx);
            }),
            // What its panel opens (the pull request it pushed): the item's tab, asked for.
            cx.subscribe_in(&panel, window, |shell, _, OpenItem(key), window, cx| {
                shell.open_item_tab(key.clone(), window, cx);
            }),
        ];
        // Its tab shows the session as it is now; a session deleted closes its tab, or leaves
        // its item's.
        let observe = cx.observe_in(&model, window, |shell, model, window, cx| {
            if model.read(cx).deleted() {
                shell.forget(model.read(cx).key(), window, cx);
                return;
            }
            shell.mark_read(cx);
            cx.notify();
        });
        let shown = cx.observe(&panel, |_, _, cx| cx.notify());
        Conversation {
            key,
            model,
            panel,
            details,
            _model: observe,
            _panel: shown,
            _opens: opens,
        }
    }

    /// Session `key` was deleted: its tab closes, an item's tab showing it starts again.
    fn forget(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        for tab in self.tabs.iter_mut() {
            if let OpenTab::Item(tab) = tab
                && tab
                    .conversation
                    .as_ref()
                    .is_some_and(|conversation| conversation.key == key)
            {
                // Its conversation starts in the column again.
                tab.conversation = None;
            }
        }
        let session_tab = self
            .tabs
            .find(|tab| matches!(tab, OpenTab::Session(tab) if tab.conversation.key == key));
        if let Some(index) = session_tab {
            self.close(index, window, cx);
        }
        cx.notify();
    }

    /// Opens session `key` (`started` just now, when it was) in a tab, or brings forward the tab
    /// showing it. One just started about an item whose tab is open goes in that tab.
    fn open_tab_of(
        &mut self,
        key: SessionKey,
        started: Option<StartedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.tabs.find(|tab| tab.session() == Some(key)) {
            self.activate(index, window, cx);
            return;
        }
        let about = started.as_ref().and_then(|started| started.about.clone());
        if let Some(item) = about.as_ref()
            && let Some(index) = self
                .tabs
                .find(|tab| matches!(tab, OpenTab::Item(tab) if &tab.key == item && tab.conversation.is_none()))
        {
            let conversation = self.conversation(key, started, window, cx);
            if let Some(tab) = self.item_tab(item) {
                tab.show(conversation, cx);
            }
            self.activate(index, window, cx);
            return;
        }
        if started.is_some() {
            self.show(Place::Agents, cx);
        }
        self.load_session(key, started, window, cx);
    }

    /// Reads session `key` (`known` before it is read: started just now, say) and makes its page,
    /// in a tab of its own.
    fn load_session(
        &mut self,
        key: SessionKey,
        known: Option<StartedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let about = known.as_ref().and_then(|known| known.about.clone());
        let conversation = self.conversation(key, known, window, cx);
        let about = about.or_else(|| {
            let model = conversation.model.read(cx);
            match model.summary()?.about.as_ref()? {
                gargouille_model::agent::SessionAbout::Item(key) => Some(key.clone()),
            }
        });
        let home = about.map(|about| {
            let model = self.bridge.update(cx, |bridge, cx| bridge.open(about.clone(), cx));
            (about, self.item_panel(model, Placement::Alone, window, cx))
        });
        self.put(OpenTab::Session(Box::new(SessionTab {
            conversation,
            home,
            page: Page::default(),
        })));
        self.follow_active(cx);
    }

    /// Opens a new session's draft, about no item ([`Shell::open_draft`]).
    pub fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_draft(Vec::new(), window, cx);
    }

    /// The name of the agent of `model`'s session.
    fn agent_name(&self, model: &Entity<SessionModel>, cx: &App) -> SharedString {
        let list = self.bridge.read(cx).sessions().read(cx);
        let id = model
            .read(cx)
            .summary()
            .map(|summary| summary.agent.clone())
            .or_else(|| list.summary(model.read(cx).key()).map(|summary| summary.agent.clone()))
            .unwrap_or_default();
        self.agent_named(&id, cx)
    }

    /// The name of agent `id`, as configured; its id when it no longer is.
    fn agent_named(&self, id: &str, cx: &App) -> SharedString {
        let list = self.bridge.read(cx).sessions().read(cx);
        list.agents()
            .iter()
            .find(|agent| agent.id == id)
            .map_or_else(|| id.to_owned().into(), |agent| agent.name.clone().into())
    }

    /// The active tab's agent replied while the user looks at it: it is read.
    fn mark_read(&self, cx: &mut Context<Self>) {
        let Some(conversation) = self.tabs.active().and_then(OpenTab::conversation) else {
            return;
        };
        let model = conversation.model.read(cx);
        if model.summary().is_some_and(|summary| summary.unread) {
            // One-shot: the change comes back through the bridge.
            drop(self.bridge.read(cx).engine().mark_session_read(model.key()));
        }
    }

    /// Shows linked item `to` under the active tab's margin list, at what its link points at; the
    /// tab's own item shows again when it is the one chosen.
    fn choose(&mut self, to: impl Into<Destination>, window: &mut Window, cx: &mut Context<Self>) {
        let Destination { item: key, link } = to.into();
        let own = match self.tabs.active() {
            Some(OpenTab::Item(tab)) => Some(tab.key.clone()),
            Some(OpenTab::Session(tab)) => tab.home.as_ref().map(|(home, _)| home.clone()),
            Some(OpenTab::Draft(_) | OpenTab::View(_) | OpenTab::Review(_) | OpenTab::Waiting(_)) | None => return,
        };
        let shown = self
            .tabs
            .active_mut()
            .and_then(OpenTab::page_mut)
            .and_then(|page| page.chosen.as_ref().map(|chosen| chosen.key.clone()));
        // Chosen again: it stays.
        if shown.as_ref() != Some(&key) {
            let chosen = if own.as_ref() == Some(&key) {
                None
            } else {
                let model = self.bridge.update(cx, |bridge, cx| bridge.open(key.clone(), cx));
                let panel = self.item_panel(model, Placement::Alone, window, cx);
                Some(Chosen { key, panel })
            };
            if let Some(page) = self.tabs.active_mut().and_then(OpenTab::page_mut) {
                page.chosen = chosen;
            }
            // A session's tab: the inbox selects the item chosen.
            self.follow_active(cx);
        }
        // The panel shown now is its own: it keeps what is pointed at in it, and forgets it when
        // the item alone is asked for.
        if let Some((panel, _)) = self.panels().into_iter().find(|(_, shown)| *shown) {
            panel.update(cx, |panel, cx| panel.point_at(link.as_ref(), cx));
        }
    }

    /// Shows `to` where it was clicked (a chip in a conversation, a reference): in the active
    /// tab's margin when its list holds it, as drawn ([`listed_in`]), chosen there; otherwise in
    /// its own tab. Its menu's "Open" always opens its tab. A link to the code opens its review.
    pub fn show_item(&mut self, to: impl Into<Destination>, window: &mut Window, cx: &mut Context<Self>) {
        let to = to.into();
        if self.open_on_the_code(&to, window, cx) {
            return;
        }
        if self.margin_lists(&to.item, cx) {
            self.choose(to, window, cx);
        } else {
            self.open_item(to, window, cx);
        }
    }

    /// What an item tab's margin lists first: the item, then the items it links.
    fn item_first(key: &ItemKey, model: &Entity<ItemModel>, cx: &App) -> Vec<Listed> {
        let mut first = vec![Listed {
            key: key.clone(),
            relation: None,
        }];
        if let Some(view) = model.read(cx).view() {
            first.extend(
                crate::parts::item::links(view)
                    .into_iter()
                    .map(|(key, relation)| Listed {
                        key,
                        relation: Some(relation),
                    }),
            );
        }
        first
    }

    /// What a session tab's margin lists first: the item it is about, when it is.
    fn session_first(tab: &SessionTab) -> Vec<Listed> {
        tab.home
            .iter()
            .map(|(key, _)| Listed {
                key: key.clone(),
                relation: None,
            })
            .collect()
    }

    /// Whether the active tab's margin lists `key`, or the stack that holds it, as it draws its list
    /// ([`listed_in`]): the tab's item, the items an item's tab links (a session's own tab lists only its item), and
    /// those its session links; only of a source the app knows.
    fn margin_lists(&self, key: &ItemKey, cx: &App) -> bool {
        let (first, conversation) = match self.tabs.active() {
            Some(OpenTab::Item(tab)) => (Self::item_first(&tab.key, &tab.model, cx), tab.conversation.as_ref()),
            Some(OpenTab::Session(tab)) => (Self::session_first(tab), Some(&tab.conversation)),
            Some(OpenTab::Draft(_) | OpenTab::View(_) | OpenTab::Review(_) | OpenTab::Waiting(_)) | None => {
                return false;
            }
        };
        let links = conversation.map_or(&[][..], |conversation| conversation.model.read(cx).links());
        let source = |listed: &ItemKey| self.source(listed).is_some();
        let live = self.bridge.read(cx).live();
        let holds = |stack: &ItemKey, key: &ItemKey| live.holds(stack, key);
        let known = Known {
            source: &source,
            holds: &holds,
        };
        known.row_of(&listed_in(&first, links, &known), key).is_some()
    }

    /// Makes the tab at `index` the active one, its page made if it waited.
    pub fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate(index) {
            self.follow_active(cx);
            self.wake(window, cx);
        }
    }

    /// Closes the tab at `index`.
    pub fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| tabs.close(index).is_some());
    }

    /// Closes tabs with `close`, saying whether one closed: every close goes through here, so
    /// the focus the centre had goes to its action once none is left ([`CenterFocus::close`]).
    fn close_with(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: impl FnOnce(&mut Tabs<OpenTab>) -> bool,
    ) {
        if self.focus.close(&mut self.tabs, window, cx, close) {
            self.follow_active(cx);
            self.wake(window, cx);
        }
    }

    /// Closes the tab `id`, where it is now: nothing once it closed.
    fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| {
            tabs.index_of(id).is_some_and(|index| tabs.close(index).is_some())
        });
    }

    /// Closes every tab but `id`, each as its close button does.
    fn close_others(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| {
            tabs.index_of(id).is_some_and(|index| tabs.close_others(index) > 0)
        });
    }

    /// Closes the tabs to the right of `id`, each as its close button does.
    fn close_to_the_right(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| {
            tabs.index_of(id)
                .is_some_and(|index| tabs.close_to_the_right(index) > 0)
        });
    }

    /// Closes every tab, each as its close button does.
    fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| tabs.close_all() > 0);
    }

    /// Closes the active tab.
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with(window, cx, |tabs| {
            tabs.active_index().is_some_and(|index| tabs.close(index).is_some())
        });
    }

    /// Activates the next tab (`forward`) or the previous one, round from the ends.
    pub fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.step(forward);
        self.follow_active(cx);
        self.wake(window, cx);
    }

    /// The list selects what the active tab shows: one item at most, a session's tab the item
    /// chosen in its margin (never every item it links). What is open is told, to be kept.
    fn follow_active(&mut self, cx: &mut Context<Self>) {
        cx.emit(TabsChanged);
        let item = self.tabs.active().and_then(OpenTab::shown_item).cloned();
        let session = self.tabs.active().and_then(OpenTab::session);
        let view = self.tabs.active().and_then(OpenTab::view).cloned();
        self.inbox.update(cx, |inbox, cx| inbox.set_selected(item, cx));
        self.views.update(cx, |views, cx| views.set_selected(view, cx));
        self.sessions
            .update(cx, |sessions, cx| sessions.set_selected(session, cx));
        self.mark_read(cx);
        self.show_panels(cx);
        cx.notify();
    }

    /// Tells each item panel whether it is shown: the active tab's margin (its linked item
    /// chosen, else its own). A panel shown has its running checks read again.
    fn show_panels(&self, cx: &mut Context<Self>) {
        for (panel, shown) in self.panels() {
            panel.update(cx, |panel, cx| panel.set_shown(shown, cx));
        }
    }

    /// The panels shown (as `show_panels` says) read their details again when stale
    /// or old: the window came forward (#926).
    pub fn refresh_shown(&self, cx: &App) {
        for (panel, shown) in self.panels() {
            if shown {
                panel.read(cx).refresh_if_old(cx);
            }
        }
    }

    /// Each item panel of the tabs, and whether it is shown: the active tab's margin (its linked
    /// item chosen, else its own).
    fn panels(&self) -> Vec<(Entity<ItemPanel>, bool)> {
        let active = self.tabs.active_index();
        let mut panels: Vec<(Entity<ItemPanel>, bool)> = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let (own, page) = match tab {
                OpenTab::Item(tab) => (Some(&tab.panel), &tab.page),
                OpenTab::Session(tab) => (tab.home.as_ref().map(|(_, panel)| panel), &tab.page),
                OpenTab::Draft(_) | OpenTab::View(_) | OpenTab::Review(_) | OpenTab::Waiting(_) => continue,
            };
            let margin = active == Some(index);
            let chosen = page.chosen.as_ref().map(|chosen| &chosen.panel);
            if let Some(chosen) = chosen {
                panels.push((chosen.clone(), margin));
            }
            if let Some(own) = own {
                panels.push((own.clone(), margin && chosen.is_none()));
            }
        }
        panels
    }

    fn source(&self, key: &ItemKey) -> Option<SourceIdentity> {
        self.setup.kind(key.kind()).map(|kind| kind.identity())
    }

    /// What an item tab shows: its kind and state (as read, or as the inbox said), its source.
    fn mark(&self, tab: &ItemTab, cx: &App) -> (ItemType, ItemState, Option<SourceIdentity>) {
        let (item_type, state) = tab
            .model
            .read(cx)
            .view()
            .map(|view| (view.row.item.item_type, view.row.item.state))
            .or(tab.known)
            .unwrap_or_else(|| (tab.key.item_type(), ItemState::Unknown));
        (item_type, state, self.source(&tab.key))
    }

    /// The rail; the place shown is selected while its list is, or is wanted (`selected`).
    fn render_rail(&self, selected: bool, cx: &mut Context<Self>) -> Rail {
        let needs_me = self.inbox.read(cx).needs_me() > 0;
        let agents_need_me = self.sessions.read(cx).needs_me(cx) > 0;
        Place::ALL
            .into_iter()
            .fold(Rail::new("rail", text("rail.label")), |rail, place| {
                rail.item(
                    RailItem::new(format!("place-{}", place.id()), place.icon(), place.name())
                        .active(selected && place == self.place)
                        .dot((place == Place::Inbox && needs_me) || (place == Place::Agents && agents_need_me))
                        .on_click(cx.listener(move |shell, _: &ClickEvent, window, cx| shell.go_to(place, window, cx))),
                )
            })
    }

    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> SidePanel {
        let place = self.place;
        let header = PanelHeader::new(format!("{}-header", place.id()), place.name())
            .on_collapse(collapse_label(place), collapse_side_panel);
        let panel = SidePanel::new(format!("{}-panel", place.id()), place.name());
        match place {
            Place::Inbox => {
                let searching = self.inbox.read(cx).is_searching();
                // Without a connection, the inbox's empty state asks for one: no hint above it.
                let rules_only = !self.inbox.read(cx).no_connections()
                    && briefs_off_shown(self.bridge.read(cx).inbox().read(cx), cx);
                // Items the agent is still sorting are not listed: the header's spinner says how
                // many (#583), the status bar how far its briefs are.
                let sorting = self.bridge.read(cx).inbox().read(cx).sorting();
                panel
                    .header(
                        header
                            .count(self.inbox.read(cx).count())
                            .when(sorting > 0, |header| {
                                header.status(Spinner::new(
                                    "inbox-sorting",
                                    rust_i18n::t!("brief.sorting.inbox", count = sorting).into_owned(),
                                ))
                            })
                            // Open, the search shows the button that closes it.
                            .show_actions(searching)
                            .action(
                                Button::icon("inbox-filter", IconName::ListFilter, text("inbox.filter"))
                                    .variant(ButtonVariant::Ghost)
                                    .size(ControlSize::Sm)
                                    .selected(searching)
                                    .on_click(cx.listener(|shell, _: &ClickEvent, window, cx| {
                                        shell.inbox.update(cx, |inbox, cx| inbox.toggle_search(window, cx));
                                    })),
                            ),
                    )
                    // Sorted by the rules only: a quiet line says so, and how to change it.
                    .when(rules_only, |panel| {
                        panel.notice(
                            Hint::new("inbox-rules-only", text("brief.off.inbox"))
                                .icon(IconName::Sparkles)
                                .on_action(
                                    text("brief.off.settings"),
                                    cx.listener(|shell, _: &ClickEvent, window, cx| {
                                        shell.open_settings(Section::Providers, window, cx);
                                    }),
                                )
                                .on_close(text("brief.off.dismiss"), |_, _, cx| BriefsOffDismissed::set(true, cx)),
                        )
                    })
                    .child(self.inbox.clone())
            }
            Place::Agents => panel
                .header(
                    header
                        .count(self.sessions.read(cx).count())
                        // The keyboard sees what the pointer does.
                        .show_actions(self.sessions.read(cx).has_focus(window, cx))
                        .action(
                            Button::icon("new-session", IconName::Plus, text("session.new.title"))
                                .variant(ButtonVariant::Ghost)
                                .size(ControlSize::Sm)
                                .on_click(cx.listener(|shell, _: &ClickEvent, window, cx| {
                                    shell.new_session(window, cx);
                                })),
                        ),
                )
                .child(self.sessions.clone()),
            Place::Views => panel
                .header(
                    header
                        .count(self.views.read(cx).count(cx))
                        // The keyboard sees what the pointer does.
                        .show_actions(self.views.read(cx).has_focus(window, cx))
                        .action(
                            Button::icon("new-view", IconName::Plus, text("views.new"))
                                .variant(ButtonVariant::Ghost)
                                .size(ControlSize::Sm)
                                .on_click(cx.listener(|shell, _: &ClickEvent, window, cx| {
                                    shell.view_form(None, None, window, cx);
                                })),
                        ),
                )
                .child(self.views.clone()),
        }
    }

    /// The open tabs, each with its mark or icon, its close button and its menu.
    fn render_tabs(&self, cx: &mut Context<Self>) -> TabBar {
        let mut bar = TabBar::new("tabs", text("tabs.label"))
            .variant(TabVariant::Editor)
            .selected(self.tabs.active_index().unwrap_or_default())
            .on_select(cx.listener(|shell, index: &usize, window, cx| shell.activate(*index, window, cx)));
        for (index, tab) in self.tabs.iter().enumerate() {
            // The tab itself, wherever it is when its button or menu is used.
            let Some(id) = self.tabs.id(index) else { continue };
            let on_close = cx.listener(move |shell, _: &ClickEvent, window, cx| shell.close_tab(id, window, cx));
            let view = match tab {
                OpenTab::Item(tab) => {
                    let engine = self.bridge.read(cx).engine();
                    let reference: SharedString = engine.reference(&tab.key).into();
                    // Its session's name once it has one, the item it is about in its tooltip.
                    let (name, about) = match &tab.conversation {
                        Some(conversation) => (session_tab_name(engine, &conversation.model, cx), Some(reference)),
                        None => (reference, None),
                    };
                    let (item_type, state, source) = self.mark(tab, cx);
                    let close = rust_i18n::t!("tabs.close", tab = name).into_owned();
                    let view = Tab::new(name)
                        .leading(move |_, _| match source {
                            Some(source) => ItemMark::new(item_type, state, source).into_any_element(),
                            None => ItemIcon::new(item_type, state).into_any_element(),
                        })
                        .on_close(close, on_close);
                    with_status(view, about, status_of(tab.conversation.as_ref(), cx))
                }
                OpenTab::Session(tab) => {
                    let engine = self.bridge.read(cx).engine();
                    let name = session_tab_name(engine, &tab.conversation.model, cx);
                    // The item it is about, if any, in its tooltip, as in an item's tab.
                    let about = tab.home.as_ref().map(|(key, _)| engine.reference(key).into());
                    let close = rust_i18n::t!("tabs.close", tab = name).into_owned();
                    let view = Tab::new(name).icon(IconName::Bot).on_close(close, on_close);
                    with_status(view, about, status_of(Some(&tab.conversation), cx))
                }
                OpenTab::Draft(_) => {
                    let name = text("session.draft.tab");
                    let close = rust_i18n::t!("tabs.close", tab = name).into_owned();
                    Tab::new(name).icon(IconName::Bot).on_close(close, on_close)
                }
                OpenTab::View(tab) => {
                    let name = self.view_name(&tab.id, cx);
                    let close = rust_i18n::t!("tabs.close", tab = name).into_owned();
                    Tab::new(name)
                        .icon(self.view_icon(&tab.id, cx))
                        .on_close(close, on_close)
                }
                OpenTab::Review(tab) => {
                    let name = review_tab_name(self.bridge.read(cx).engine(), &tab.key);
                    let close = rust_i18n::t!("tabs.close", tab = name).into_owned();
                    Tab::new(name).icon(IconName::FileDiff).on_close(close, on_close)
                }
                OpenTab::Waiting(waiting) => {
                    let (name, tab) = self.waiting_tab(waiting, cx);
                    let close = rust_i18n::t!("tabs.close", tab = name).into_owned();
                    tab.on_close(close, on_close)
                }
            };
            bar = bar.tab(view.context_menu(tab_menu(cx.weak_entity(), id)));
        }
        bar
    }

    fn render_center(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let document = if let Some(tab) = self.tabs.active() {
            self.render_open(tab, cx)
        } else {
            // Nothing open: no tabs, so no head (nor its rule); what to do instead.
            let start = cx.listener(|shell, _: &ClickEvent, window, cx| shell.new_session(window, cx));
            let empty = Empty::new("center-none", IconName::Inbox, text("center.none.title"))
                .description(text("center.none.description"))
                .action(
                    Button::new("center-none-start", text("session.new.title"))
                        .leading_icon(IconName::Plus)
                        .track_focus(&self.focus.action)
                        .on_click(start),
                );
            let empty = commands::main_shortcuts(&self.commands(window, cx))
                .into_iter()
                .fold(empty, |empty, (label, keys)| empty.shortcut(label, keys));
            Document::new("document", text("center.label")).child(empty)
        };
        div()
            .id("center")
            .test_support()
            .track_focus(&self.focus.center)
            .role(Role::Main)
            .aria_label(text("center.label"))
            .size_full()
            .child(document)
    }

    /// The open tab `active`'s document, under its head: the tabs, where it lives.
    fn render_open(&self, active: &OpenTab, cx: &mut Context<Self>) -> Document {
        let mut head = DocumentHead::new("head", self.render_tabs(cx));
        let engine = Arc::clone(self.bridge.read(cx).engine());
        let document =
            match active {
                OpenTab::Item(tab) => {
                    let key = &tab.key;
                    if let Some(source) = self.source(key) {
                        // Tickets live on a host, not in a container.
                        let place = if key.path().is_empty() { key.host() } else { key.path() };
                        head = head.part(SourceMark::new("head-source", source), place.to_owned());
                    }
                    if tab.conversation.is_none() {
                        head = tab.start.session.read(cx).standing(head);
                    }
                    let name: SharedString = engine.reference(key).into();
                    let column = self.render_item_column(tab, cx);
                    let first = Self::item_first(key, &tab.model, cx);
                    let shown = Shown {
                        name: name.clone(),
                        first,
                        own: Some((key, &tab.panel)),
                        conversation: tab.conversation.as_ref(),
                        page: &tab.page,
                    };
                    self.with_margin(Document::new("document", name).child(column), &shown, cx)
                }
                OpenTab::Session(tab) => {
                    let name = session_tab_name(&engine, &tab.conversation.model, cx);
                    let first = Self::session_first(tab);
                    let shown = Shown {
                        name: tab
                            .home
                            .as_ref()
                            .map_or_else(|| name.clone(), |(key, _)| engine.reference(key).into()),
                        first,
                        own: tab.home.as_ref().map(|(key, panel)| (key, panel)),
                        conversation: Some(&tab.conversation),
                        page: &tab.page,
                    };
                    let document = Document::new("document", name).child(tab.conversation.panel.clone());
                    self.with_margin(document, &shown, cx)
                }
                // Nothing to show beside it yet: its conversation starts in the column. Its head says
                // what its session will be, as a session's does.
                OpenTab::Draft(tab) => {
                    head = tab.panel.read(cx).head(head, cx);
                    Document::new("document", text("session.draft.tab")).child(tab.panel.clone())
                }
                OpenTab::View(tab) => {
                    head = self.view_head(head, tab, cx);
                    self.view_document(tab, cx)
                }
                // A review takes the width: its files at its left, its changes beside them.
                OpenTab::Review(tab) => {
                    let key = &tab.key;
                    if let Some(source) = self.source(key) {
                        head = head.part(SourceMark::new("head-source", source), key.path().to_owned());
                    }
                    for element in ReviewPage::head_trailing(&tab.page, cx) {
                        head = head.trailing(element);
                    }
                    Document::new("document", review_tab_name(&engine, key))
                        .wide(true)
                        .child(tab.page.clone())
                }
                // Until the list naming what it shows is read, right after the start.
                OpenTab::Waiting(waiting) => Document::new("document", self.waiting_tab(waiting, cx).0)
                    .child(Empty::new("tab-loading", IconName::Inbox, text("tabs.loading"))),
            };
        // Its session's agent, folder, state and actions, after where its item lives, as the
        // frame's mockups show them.
        if let Some(conversation) = active.conversation() {
            head = conversation.panel.update(cx, |panel, cx| panel.head(head, cx));
        }
        document.head(head)
    }

    /// What view `id` is called, as listed.
    fn view_name(&self, id: &ViewId, cx: &App) -> SharedString {
        self.bridge
            .read(cx)
            .views()
            .read(cx)
            .get(id)
            .map_or_else(SharedString::default, crate::pages::views::name)
    }

    /// The icon of view `id`, as listed.
    fn view_icon(&self, id: &ViewId, cx: &App) -> IconName {
        self.bridge
            .read(cx)
            .views()
            .read(cx)
            .get(id)
            .map_or(IconName::ListFilter, crate::pages::views::icon)
    }

    /// A view's head: what it reads and how it shows it, where an item's tab says where the item
    /// lives; the view's menu at its end: editing, showing a board as a list or as its board,
    /// duplicating, deleting.
    fn view_head(&self, head: DocumentHead, tab: &ViewTab, cx: &mut Context<Self>) -> DocumentHead {
        let Some(info) = self.bridge.read(cx).views().read(cx).get(&tab.id).cloned() else {
            return head;
        };
        let parts: Vec<(AnyElement, SharedString)> = match (&tab.id, &info.saved) {
            (ViewId::List(_) | ViewId::Board(_), _) => {
                let Some(feed) = info.feed.clone() else { return head };
                let connections = self.connections.read(cx);
                let kind = connections
                    .get(&feed.connection)
                    .and_then(|connection| self.setup.kind(&connection.kind));
                let label = kind
                    .and_then(|kind| kind.feed_kinds().iter().find(|known| known.id == feed.kind))
                    .map_or(feed.kind.as_str(), |known| known.label);
                let about = crate::pages::settings::feed_about(&feed, label);
                let mut parts = Vec::new();
                if let Some(kind) = kind {
                    parts.push((
                        SourceMark::new("head-source", kind.identity()).into_any_element(),
                        SharedString::from(feed.connection.clone()),
                    ));
                }
                parts.push((crate::pages::views::icon(&info).into_any_element(), about));
                parts
            }
            (_, Some(saved)) => self.saved_view_parts(&info, saved, cx),
            (id, None) => vec![
                (
                    crate::pages::views::icon(&info).into_any_element(),
                    text(&format!("views.query.{}", view_slug(id))),
                ),
                (IconName::ListChecks.into_any_element(), text("views.query.by_state")),
            ],
        };
        let head = parts.into_iter().fold(head, |head, (mark, said)| head.part(mark, said));
        let page = tab.page.read(cx);
        let (board, as_list) = (page.is_board(), !page.shows_board());
        let (page, shell) = (tab.page.clone(), cx.entity().downgrade());
        // A connection's default view may be hidden.
        let hide = info
            .feed
            .as_ref()
            .map(|feed| feed.connection.clone())
            .zip(info.default_view);
        let connections = self.connections.clone();

        head.trailing(DropdownMenu::new(
            Button::icon("view-menu", IconName::Ellipsis, text("views.menu"))
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            move |_, _| {
                let mut menu = Menu::new();
                if let ViewId::Saved(id) = info.id {
                    let (shell, start) = (shell.clone(), info.saved.clone());
                    menu = menu.item(MenuItem::new(text("views.edit")).icon(IconName::Settings2).on_click(
                        move |_, window, cx| {
                            let start = start.clone();
                            let _ = shell.update(cx, |shell, cx| shell.view_form(Some(id), start, window, cx));
                        },
                    ));
                }
                if board {
                    let page = page.clone();
                    menu = menu.item(
                        MenuItem::new(text(if as_list {
                            "views.show_as_board"
                        } else {
                            "views.show_as_list"
                        }))
                        .icon(if as_list {
                            IconName::LayoutDashboard
                        } else {
                            IconName::List
                        })
                        .on_click(move |_, _, cx| {
                            page.update(cx, |page, cx| page.show_as_list(!as_list, cx));
                        }),
                    );
                }
                let (duplicate, of) = (shell.clone(), info.clone());
                menu = menu.item(MenuItem::new(text("views.duplicate")).icon(IconName::Copy).on_click(
                    move |_, window, cx| {
                        let _ = duplicate.update(cx, |shell, cx| shell.duplicate_view(&of, window, cx));
                    },
                ));
                if let ViewId::Saved(id) = info.id {
                    let (shell, name) = (shell.clone(), crate::pages::views::name(&info));
                    menu = menu.separator().item(
                        MenuItem::new(text("views.delete"))
                            .icon(IconName::Trash)
                            .destructive()
                            .on_click(move |_, window, cx| {
                                let name = name.clone();
                                let _ = shell.update(cx, |shell, cx| shell.delete_view(id, name, window, cx));
                            }),
                    );
                }
                if let Some((connection, view)) = hide.clone() {
                    menu = menu.item(hide_view(&connections, &shell, connection, view));
                }
                menu
            },
        ))
    }

    /// What a view of the user's reads (its feeds, with their source's mark when they share
    /// one), what it keeps of them, and how it shows them.
    fn saved_view_parts(&self, info: &ViewInfo, saved: &ViewDefinition, cx: &App) -> Vec<(AnyElement, SharedString)> {
        let connections = self.connections.read(cx);
        let query = &saved.query;
        // Its feeds all removed: it keeps nothing, and says so first.
        let gone = crate::pages::views::feeds_gone(info);
        let feeds: Vec<_> = query.feeds.iter().filter_map(|id| connections.feed(id)).collect();
        let kinds: Vec<&str> = if feeds.is_empty() {
            query.sources.iter().map(String::as_str).collect()
        } else {
            feeds
                .iter()
                .filter_map(|feed| connections.get(&feed.connection))
                .map(|connection| connection.kind.as_str())
                .collect()
        };
        let one_kind = kinds
            .first()
            .filter(|first| kinds.iter().all(|kind| kind == *first))
            .and_then(|kind| self.setup.kind(kind));
        let mark = match one_kind {
            Some(kind) => SourceMark::new("head-source", kind.identity()).into_any_element(),
            None => IconName::Inbox.into_any_element(),
        };
        let reads: SharedString = if feeds.is_empty() {
            text("views.query.every_feed")
        } else {
            feeds
                .iter()
                .map(|feed| {
                    feed.name.clone().unwrap_or_else(|| {
                        connections
                            .get(&feed.connection)
                            .and_then(|connection| self.setup.kind(&connection.kind))
                            .and_then(|kind| kind.feed_kinds().iter().find(|known| known.id == feed.kind))
                            .map_or_else(|| feed.kind.clone(), |known| known.label.to_owned())
                    })
                })
                .collect::<Vec<_>>()
                .join(&text("views.list_separator"))
                .into()
        };
        let mut parts = if gone {
            vec![(IconName::CircleAlert.into_any_element(), text("views.query.feeds_gone"))]
        } else {
            vec![(mark, reads)]
        };
        let filters = crate::pages::views::filter_summary(query, &self.setup);
        if !filters.is_empty() {
            let filters: Vec<String> = filters.into_iter().map(|(_, said)| said).collect();
            parts.push((
                IconName::ListFilter.into_any_element(),
                filters.join(&text("views.query.separator")).into(),
            ));
        }
        parts.push(match saved.display {
            Display::Board => (
                IconName::LayoutDashboard.into_any_element(),
                text("views.query.as_board"),
            ),
            Display::List => (
                IconName::ListChecks.into_any_element(),
                text(&format!("views.query.by_{}", saved.group_by.as_str())),
            ),
        });
        parts
    }

    /// A view's page: a list at reading width beside the preview, as an item's tab is; a board
    /// wide, the preview in the margin it leaves.
    fn view_document(&self, tab: &ViewTab, cx: &App) -> Document {
        let page = tab.page.read(cx);
        let name = self.view_name(&tab.id, cx);
        let document = Document::new("document", name)
            .wide(page.shows_board())
            .child(tab.page.clone());
        match page.preview() {
            Some((key, head, body)) => {
                let reference = self.bridge.read(cx).engine().reference(key);
                document.margin(
                    rust_i18n::t!("views.preview.label", item = reference).into_owned(),
                    div().px(Space::Md).child(head.clone()),
                    div().px(Space::Md).child(body.clone()),
                )
            }
            None => document,
        }
    }

    /// An item tab's column: its conversation, or where one starts. What happened to the item, as
    /// its source tells, then its brief, when the model wrote one, lead the timeline: the
    /// conversation's first rows, or above where it starts, scrolling with it.
    fn render_item_column(&self, tab: &ItemTab, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        if let Some(conversation) = &tab.conversation {
            return conversation.panel.clone().into_any_element();
        }
        let now = Timestamp::now();
        let events = ItemPanel::lead_drawn(&tab.panel, cx).events;
        let leads = events
            .iter()
            .enumerate()
            .map(|(n, event)| event.marker(n, now).into_any_element())
            .chain(ItemPanel::brief(&tab.panel, cx))
            .collect();
        let session = tab.start.session.read(cx);
        let column = if session.busy() {
            let bridge = self.bridge.read(cx);
            let message = session
                .message()
                .map(|(said, items)| first_message(said, items, "start-given", session.home(items, cx), bridge, cx));
            let card = SessionStart::card(&tab.start.session, "start-steps", cx);
            starting_column(
                "item-timeline",
                leads,
                message,
                card,
                session.scroll(),
                self.start_composer(tab, cx),
            )
            .into_any_element()
        } else {
            start_column("item-timeline", leads, self.render_start(tab, cx)).into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(column))
            // Why its message was refused: found by its id and named by its words (the design
            // system's alert is neither), as a draft's.
            .children(
                tab.start
                    .session
                    .read(cx)
                    .error()
                    .cloned()
                    .map(|problem| start_problem("start-problem", problem)),
            )
            .into_any_element()
    }

    /// The composer where an item's conversation starts, or while its session does.
    fn start_composer(&self, tab: &ItemTab, cx: &App) -> Composer {
        let session = tab.start.session.read(cx);
        let label: SharedString = match self.start_agent_name(session.agent(), cx) {
            Some(agent) => rust_i18n::t!("session.composer.label", agent = agent)
                .into_owned()
                .into(),
            None => text("start.composer"),
        };
        let composer = Composer::new(
            "start-composer",
            &tab.start.composer,
            label,
            text("session.composer.send"),
            text("session.composer.stop"),
        )
        .hint(text("session.composer.hint"));
        session.composer(composer)
    }

    /// Where an item's conversation starts: the composer in the middle of the column, what the
    /// agent reads attached to it (each removable), things to ask under it.
    fn render_start(&self, tab: &ItemTab, cx: &mut Context<Self>) -> ConversationStart {
        let engine = Arc::clone(self.bridge.read(cx).engine());
        let name = engine.reference(&tab.key);
        let composer = self.start_composer(tab, cx);
        let item = tab.key.clone();
        let reads = Self::reads(tab, cx);
        let start = conversation_start(
            "start",
            rust_i18n::t!("start.label", item = name).into_owned(),
            composer,
            Reads {
                items: &reads,
                chips: "start-chip",
            },
            self.bridge.read(cx),
            |left| {
                let item = item.clone();
                cx.listener(move |shell, _: &ClickEvent, _, cx| shell.leave_out(&item, left.clone(), cx))
            },
            cx,
        );
        // How its last start ended, when it did without a session.
        let start = start.when_some(
            SessionStart::card(&tab.start.session, "start-steps", cx),
            ConversationStart::above,
        );
        let mut start = SessionStart::settings(
            &tab.start.session,
            start,
            ("start-agent", "start-place", "start-worktree"),
            cx,
        );
        let suggestions = tab
            .model
            .read(cx)
            .view()
            .map_or_default(crate::parts::item::suggestions);
        for (index, said) in suggestions.into_iter().enumerate() {
            let item = tab.key.clone();
            start = start.suggestion(
                Button::new(("start-suggestion", index), text(said))
                    .leading_icon(IconName::Sparkles)
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .on_click(cx.listener(move |shell, _: &ClickEvent, window, cx| {
                        let prompt = Prompt::new(text(said).to_string());
                        shell.start_with_suggestion(&item, prompt, window, cx);
                    })),
            );
        }
        start.pb(Space::Xl)
    }

    /// The other sessions that link item `key` (`besides` the one its tab shows: started with it
    /// among other items, say), "Also in", each opening its session's tab; none when there are
    /// none.
    fn also_in(&self, key: &ItemKey, besides: Option<SessionKey>, cx: &mut Context<Self>) -> Option<Collapsible> {
        let list = self.bridge.read(cx).sessions().read(cx);
        let rows: Vec<Item> = list
            .linking(key, besides)
            .map(|row| {
                let session = row.key;
                Item::new(ElementId::Name(format!("also-in-{}", session.0).into()))
                    .size(ItemSize::Sm)
                    .title(row.title.clone())
                    .description(row.agent.clone())
                    .link(true)
                    .on_click(cx.listener(move |shell, _, window, cx| shell.open_session(session, window, cx)))
            })
            .collect();
        (!rows.is_empty()).then(|| {
            Collapsible::new("also-in", text("session.also_in"))
                .count(rows.len())
                .open(true)
                .content(div().flex().flex_col().gap(Space::Xxs).children(rows))
        })
    }

    /// Over change `key`, shown in the margin by `panel`: its place in its stack, and the way to
    /// the others and to the stack itself, all shown there too; `None` when it is in none known.
    /// `listed`: the items of the margin's list.
    fn stack_strip(
        &self,
        key: &ItemKey,
        panel: &Entity<ItemPanel>,
        listed: &[ItemKey],
        cx: &Context<Self>,
    ) -> Option<StackStrip> {
        let bridge = self.bridge.read(cx);
        let live = bridge.live();
        let place = panel.read(cx).stack_place(cx);
        // As the change itself says. Else the stack whose row is the one chosen above it; else, its
        // details not read yet, any that holds it: once read, they say it is in none.
        let (stack, held) = if let Some(place) = &place {
            (place.stack.clone(), live.stack(&place.stack))
        } else if let Some(row) = listed.iter().find(|row| live.holds(row, key)) {
            (row.clone(), live.stack(row))
        } else if panel.read(cx).details_read(cx) {
            return None;
        } else {
            let (stack, held) = live.stack_of(key)?;
            (stack, Some(held))
        };
        let at = held.as_ref().and_then(|held| {
            let at = held.changes.iter().position(|change| change.key == *key)?;
            Some((at + 1, held.progress()))
        });
        let (position, progress, entries) = match (at, &held, &place) {
            (Some((position, progress)), Some(held), _) => {
                let entries = stacks::entries(held, bridge.engine(), self.source(&stack)?);
                (position, progress, entries)
            }
            // What the stack holds is not read yet, or was read before this change joined it: the
            // engine reads it again when the change's details say so.
            (_, _, Some(place)) => {
                let progress = live.progress(&stack).unwrap_or(StackProgress {
                    changes: place.size,
                    merged: 0,
                });
                (usize::try_from(place.position).ok()?, progress, Vec::new())
            }
            _ => return None,
        };
        let state = live
            .item(&stack)
            .map_or(ItemState::Unknown, |stack| stack.read(cx).state);
        let labels = StackStripLabels {
            place: rust_i18n::t!("stack.place", position = position, count = progress.changes)
                .into_owned()
                .into(),
            list: text("stack.list"),
            whole: text("stack.whole"),
            whole_detail: stacks::merged_said(progress),
            previous: text("stack.previous"),
            next: text("stack.next"),
            loading: text("stack.loading"),
        };
        let shell = cx.entity().downgrade();
        Some(
            StackStrip::new("stack-strip", position, state, entries, labels)
                .track_focus(&self.strip)
                .on_go(move |target, window, cx| {
                    let _ = shell.update(cx, |shell, cx| match target {
                        StackTarget::Whole => shell.show_stack(stack.clone(), window, cx),
                        StackTarget::Change(change) => shell.choose(change.clone(), window, cx),
                    });
                }),
        )
    }

    /// Shows `stack` in the margin, the focus on the changes it holds: the way back from one of
    /// them, whose strip is gone.
    fn show_stack(&mut self, stack: ItemKey, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(stack, window, cx);
        if let Some((panel, _)) = self.panels().into_iter().find(|(_, shown)| *shown) {
            let focus = panel.read(cx).stacked_focus().clone();
            window.focus(&focus, cx);
        }
    }

    /// `document` with its margin, always shown: the linked items on top, the chosen one under
    /// them, a session's details after it; the item alone when the list would only repeat it.
    fn with_margin(&self, document: Document, shown: &Shown<'_>, cx: &mut Context<Self>) -> Document {
        let (choose, open): (OpenHandler, OpenHandler) = {
            let (choosing, opening) = (cx.entity().downgrade(), cx.entity().downgrade());
            (
                Rc::new(move |key, window, cx| {
                    let _ = choosing.update(cx, |shell, cx| shell.choose(key.clone(), window, cx));
                }),
                Rc::new(move |key, window, cx| {
                    let _ = opening.update(cx, |shell, cx| shell.open_item_tab(key.clone(), window, cx));
                }),
            )
        };
        let bridge = self.bridge.read(cx);
        let chosen = shown.page.chosen.as_ref();
        let chosen_key = chosen.map(|chosen| &chosen.key).or(shown.own.map(|(key, _)| key));
        let source = |key: &ItemKey| self.source(key);
        let margin = Margin {
            engine: bridge.engine(),
            live: bridge.live(),
            source: &source,
            chosen: chosen_key,
            choose: &choose,
            open: &open,
        };
        let linked = margin.linked_items(
            &shown.first,
            shown.conversation.map(|conversation| &conversation.model),
            cx,
        );
        // The other sessions of the item shown: the one chosen, else the tab's own.
        let also_in =
            chosen_key.and_then(|key| self.also_in(key, shown.conversation.map(|conversation| conversation.key), cx));
        // A list holding only the item shown under it would repeat it: no top part then. Not
        // while another item is shown (chosen, then no longer linked): its list is the way back.
        let repeats_only_its_item = shown.own.is_some_and(|(own, _)| {
            linked.lists_only(own) && also_in.is_none() && chosen.is_none_or(|chosen| &chosen.key == own)
        });
        let top = (!repeats_only_its_item).then(|| {
            div()
                .px(Space::Xs)
                .flex()
                .flex_col()
                .gap(Space::Md)
                .children(linked.offered)
                .child(linked.linked)
                .children(also_in)
        });
        // A row drawn above the item shown, in sight, names it: its header doesn't again. One
        // folded under "Merged or closed" doesn't: the header names it.
        let named_above = !repeats_only_its_item && chosen_key.is_some_and(|key| linked.in_sight.contains(key));
        let panel = chosen
            .map(|chosen| &chosen.panel)
            .or(shown.own.map(|(_, panel)| panel))
            .cloned();
        if let Some(panel) = &panel {
            panel.update(cx, |panel, cx| panel.set_named_above(named_above, cx));
        }
        let document = match &panel {
            Some(panel) => document.margin_scroll(panel.read(cx).scroll()),
            None => document,
        };
        let strip = chosen_key
            .zip(panel.as_ref())
            .and_then(|(key, panel)| self.stack_strip(key, panel, &linked.listed, cx));
        let item = div()
            .flex()
            .flex_col()
            .gap(Space::Lg)
            .children(strip)
            .children(panel)
            .children(shown.conversation.map(|conversation| conversation.details.clone()));
        let label = rust_i18n::t!("margin.label", item = shown.name).into_owned();
        match top {
            Some(top) => document.margin(label, top, item),
            None => document.margin_item(label, item),
        }
    }
}

/// The tabs a frame starts with: those `open` in the one before, each waiting until it is looked
/// at.
fn tabs_of(open: OpenTabs) -> Tabs<OpenTab> {
    let mut tabs = Tabs::default();
    for opened in open.tabs {
        tabs.push(OpenTab::Waiting(Waiting::new(opened)));
    }
    if let Some(active) = open.active {
        tabs.activate(active);
    }
    tabs
}

/// What a tab with a margin shows in it.
struct Shown<'a> {
    /// What the margin is named after: its item, or its session.
    name: SharedString,
    /// The items listed before a session's links: the tab's own, those it links.
    first: Vec<Listed>,
    /// The tab's own item and its panel, shown when no other is chosen.
    own: Option<(&'a ItemKey, &'a Entity<ItemPanel>)>,
    /// Its conversation, whose links and details the margin shows.
    conversation: Option<&'a Conversation>,
    page: &'a Page,
}

/// Item `key`, then the items it links (`linked`), but those `left_out`, each once.
fn reads_of(key: &ItemKey, linked: Vec<(ItemKey, SharedString)>, left_out: &[ItemKey]) -> Vec<ItemKey> {
    std::iter::once(key.clone())
        .chain(linked.into_iter().map(|(key, _)| key))
        .filter(|key| !left_out.contains(key))
        .fold(Vec::new(), |mut keys, key| {
            if !keys.contains(&key) {
                keys.push(key);
            }
            keys
        })
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Collapsed, the list is left out: the centre takes its room. So it is while the window
        // is too narrow for it beside a page and its margin: the reading column keeps its room.
        // Left out, its place is selected only if it was asked for, the status bar saying why.
        let list = self.list(window, cx);
        let wanted = list == List::LeftOut && self.list_wanted;
        let frame = AppFrame::new("window")
            .label(text("app.name"))
            .rail(self.render_rail(list == List::Shown || wanted, cx));
        let frame = if list == List::Shown {
            frame.left(self.render_list(window, cx))
        } else {
            frame
        };
        let version = version::version(cx);
        let status = self.status.read(cx).bar("status", text("status.label"), cx);
        let status = if wanted {
            status.start(status::list_hidden(cx))
        } else {
            status
        };
        let frame = frame.center(self.render_center(window, cx)).status(status.end(version));
        frame.title_bar(self.chrome.read(cx).title_bar(cx).center(self.palette.clone()))
    }
}

/// What a tab says of the agent of `conversation`, if any. The tab follows the session's model, so
/// it stays current.
fn status_of(conversation: Option<&Conversation>, cx: &App) -> Option<(AgentState, SharedString)> {
    crate::pages::sessions::tab_status(conversation?.model.read(cx))
}

/// `tab`, its tooltip saying what it is `about` (an item's reference), then what its agent does
/// (`status`), if anything, which a dot in its close button's place shows too.
fn with_status(tab: Tab, about: Option<SharedString>, status: Option<(AgentState, SharedString)>) -> Tab {
    let tab = match &status {
        Some((state, label)) => tab.status(*state, label.clone()),
        None => tab,
    };
    match tab_tip(about, status.map(|(_, label)| label)) {
        Some(tip) => tab.tooltip(tip),
        None => tab,
    }
}

/// What a tab's tooltip says: what it is `about` (an item's reference), then what its agent does
/// (`status`), each if any.
fn tab_tip(about: Option<SharedString>, status: Option<SharedString>) -> Option<SharedString> {
    match (about, status) {
        (Some(about), Some(status)) => Some(
            rust_i18n::t!("tabs.tip.about", item = about, status = status)
                .into_owned()
                .into(),
        ),
        (Some(tip), None) | (None, Some(tip)) => Some(tip),
        (None, None) => None,
    }
}

/// What a session's tab is called: its title, as stored (an item it is about as `engine`'s
/// sources write it).
fn session_tab_name(engine: &gargouille_engine::Engine, model: &Entity<SessionModel>, cx: &App) -> SharedString {
    let model = model.read(cx);
    match model.summary() {
        Some(summary) => session_title(engine, summary).into(),
        None => rust_i18n::t!("session.title.untitled", number = model.key().0)
            .into_owned()
            .into(),
    }
}

/// The menu of the tab `id`: Close, Close other tabs, Close tabs to the right, Close all tabs,
/// each closing as its close button does. Built as it opens, from the tabs then; an entry with
/// no tab to close is disabled.
fn tab_menu(shell: WeakEntity<Shell>, id: TabId) -> impl Fn(&mut Window, &mut App) -> Menu {
    move |_, cx| {
        let Some((index, count)) = shell.upgrade().and_then(|shell| {
            shell
                .read(cx)
                .tabs
                .index_of(id)
                .map(|index| (index, shell.read(cx).tabs.len()))
        }) else {
            return Menu::new();
        };
        let entry = |label: &str, enabled: bool, close: fn(&mut Shell, TabId, &mut Window, &mut Context<Shell>)| {
            let shell = shell.clone();
            MenuItem::new(text(label))
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    let _ = shell.update(cx, |shell, cx| close(shell, id, window, cx));
                })
        };
        Menu::new()
            .item(entry("tabs.menu.close", true, Shell::close_tab))
            .item(entry("tabs.menu.close_others", count > 1, Shell::close_others))
            .item(entry(
                "tabs.menu.close_to_the_right",
                index + 1 < count,
                Shell::close_to_the_right,
            ))
            .item(entry("tabs.menu.close_all", true, |shell, _, window, cx| {
                shell.close_all(window, cx);
            }))
    }
}

/// "Hide this view", for connection `connection`'s default view `view` (#420): its tab closes
/// once it is hidden.
fn hide_view(
    connections: &Entity<ConnectionsStore>,
    shell: &gpui_kit::WeakEntity<Shell>,
    connection: String,
    view: &'static str,
) -> MenuItem {
    let (connections, shell) = (connections.clone(), shell.clone());
    MenuItem::new(text("views.hide"))
        .icon(IconName::EyeOff)
        .on_click(move |_, window, cx| {
            let hidden = connections.update(cx, |connections, cx| {
                connections.set_view_hidden(&connection, view, true, cx)
            });
            if told(hidden, window, cx).is_some() {
                let _ = shell.update(cx, |shell, cx| shell.close_active(window, cx));
            }
        })
}

/// A name for built-in view `id` in translation keys.
fn view_slug(id: &ViewId) -> &'static str {
    match id {
        ViewId::ReviewRequests => "review_requests",
        ViewId::Authored => "authored",
        ViewId::Assigned => "assigned",
        ViewId::List(_) => "list",
        ViewId::Board(_) => "board",
        ViewId::Saved(_) => "saved",
    }
}

/// The least the reading column gets beside the margin.
const READING_LEAST: Width = Width::Dock;

/// The width the frame takes around a page with its margin, its reading column at its least: the
/// rail, the margin, the gaps and paddings of the frame and the page.
pub(crate) fn page_least_width(rem: Pixels) -> Pixels {
    let widths = [Width::Rail, Width::Margin, READING_LEAST].map(|width| width.rems().to_pixels(rem));
    // The frame's padding on both sides, after the rail; the page's on both sides, its gap.
    let spaces =
        [Space::Xs, Space::Xs, Space::Xs, Space::Xl, Space::Xl, Space::Xl].map(|space| space.rems().to_pixels(rem));
    widths
        .into_iter()
        .chain(spaces)
        .fold(Pixels::ZERO, |sum, width| sum + width)
}

/// Where the place's list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Shown,
    /// Collapsed by the user (the shortcut, the header's button, the menu).
    Collapsed,
    /// Left out of a window too narrow for it beside a page and its margin.
    LeftOut,
}

/// Whether the window holds the list beside a page with its margin, the reading column at its
/// least or wider.
fn list_fits(window: &Window, cx: &App) -> bool {
    let rem = window.rem_size();
    // The list, and the edge between it and the centre.
    let list = gargouille_ui::SidePanelWidth::get(cx).to_pixels(rem) + Space::Xs.rems().to_pixels(rem);
    window.viewport_size().width >= page_least_width(rem) + list
}

/// Whether the side panel, the place's list, is collapsed: the rail and the centre only. The
/// window's, whatever the engine; the workspace stores it in `ui.toml`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SidePanelCollapsed(bool);

impl gpui_kit::Global for SidePanelCollapsed {}

impl SidePanelCollapsed {
    /// Whether it is collapsed.
    #[must_use]
    pub fn get(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|collapsed| collapsed.0)
    }

    /// Collapses the side panel, or shows it; the windows are drawn again when it changes.
    pub fn set(collapsed: bool, cx: &mut App) {
        if cx.has_global::<Self>() && Self::get(cx) == collapsed {
            return;
        }
        cx.set_global(Self(collapsed));
        cx.refresh_windows();
    }
}

/// The name of the button that collapses `place`'s list: "Hide Inbox".
fn collapse_label(place: Place) -> SharedString {
    rust_i18n::t!("panel.collapse", place = place.name())
        .into_owned()
        .into()
}

/// What the side panel's collapse button does: what its shortcut does (shown, the panel
/// collapses).
fn collapse_side_panel(_: &ClickEvent, window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(ToggleSidePanel), cx);
}

/// A review's tab, named after its pull or merge request: "Review · acme/widget#12".
fn review_tab_name(engine: &gargouille_engine::Engine, key: &ItemKey) -> SharedString {
    rust_i18n::t!("review.tab", item = engine.reference(key))
        .into_owned()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tabs_tooltip_says_its_item_then_what_its_agent_does() {
        let tip = |about: Option<&str>, status: Option<&str>| {
            tab_tip(about.map(SharedString::from), status.map(SharedString::from)).map(String::from)
        };
        assert_eq!(
            tip(Some("acme/widget#1"), Some("Working")).as_deref(),
            Some("acme/widget#1 · Working")
        );
        assert_eq!(tip(Some("acme/widget#1"), None).as_deref(), Some("acme/widget#1"));
        assert_eq!(tip(None, Some("Working")).as_deref(), Some("Working"));
        assert_eq!(tip(None, None), None);
    }
}
