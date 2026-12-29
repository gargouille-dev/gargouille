//! The settings, in a dialog over the window: a search over the tree of their pages, and the page
//! chosen in it.
//!
//! It belongs to the window, not to its frame: an engine that could not start may once the settings
//! changed, which makes a new frame, and the settings stay open over it.

use std::rc::Rc;

use gargouille_ui::tokens::{Space, Typography, TypographyExt as _, Width};
use gargouille_ui::{
    DialogHandle, FoundState, IconName, Input, InputEvent, InputState, Label, LargeDialog, Separator, Tree, TreeEvent,
    TreeState, open_large_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, FocusHandle, Focusable, FontWeight, Role, Subscription, TestSupportExt as _, Window,
    div,
};

use super::matching::Query;
use super::navigation::Place;
use super::pages::{
    AgentPage, AgentsPage, AppearancePage, ConnectionPage, ConnectionsPage, NotificationsPage, ProvidersPage,
};
use super::search::Results;
use super::{Section, SettingsPage, Stores};
use crate::text;

/// What opens a page of the settings: a connection's from its row, the agents' from a session's
/// start.
pub type OpenPage = Rc<dyn Fn(SettingsPage, &mut Window, &mut App)>;

/// The settings' dialog: whether it is open, the page it shows, or showed last.
pub struct SettingsDialog {
    stores: Stores,
    /// What is searched for.
    field: Entity<InputState>,
    /// What the search finds; none while nothing is searched for.
    results: Option<Results>,
    tree: Entity<TreeState>,
    /// The setting the search found, marked in the page shown; each page's own.
    found: Entity<FoundState>,
    page: SettingsPage,
    /// The view of `page`, made when it is chosen, while the dialog is open.
    view: Option<AnyView>,
    dialog: DialogHandle,
    /// What has the focus once the dialog closed, when what had it before is gone.
    home: FocusHandle,
    _subscriptions: [Subscription; 5],
}

impl std::fmt::Debug for SettingsDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsDialog")
            .field("page", &self.page)
            .field("open", &self.is_open())
            .finish_non_exhaustive()
    }
}

impl Focusable for SettingsDialog {
    /// Its search field's.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl SettingsDialog {
    /// The dialog of `stores`, closed; on the connections at first. Closed when what had the
    /// focus before is gone, it gives it to `home`.
    pub(crate) fn new(stores: Stores, home: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page = SettingsPage::Section(Section::Connections);
        let rows = stores.rows(cx);
        let tree = cx.new(|cx| {
            let mut tree = TreeState::new(rows, cx);
            tree.choose(&page.row(), cx);
            tree
        });
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(text("settings.search")));
        let subscriptions = [
            cx.observe_in(&stores.connections, window, |dialog, _, window, cx| {
                dialog.follow(window, cx);
            }),
            cx.observe_in(&stores.agents, window, |dialog, _, window, cx| {
                dialog.follow(window, cx);
            }),
            cx.observe_in(&stores.providers, window, |dialog, _, window, cx| {
                dialog.follow(window, cx);
            }),
            cx.subscribe_in(&tree, window, |dialog, _, TreeEvent::Chosen(row), window, cx| {
                dialog.go(row, window, cx);
            }),
            cx.subscribe_in(&field, window, |dialog, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    dialog.search(window, cx);
                }
            }),
        ];
        Self {
            stores,
            field,
            results: None,
            tree,
            found: cx.new(|_| FoundState::new()),
            page,
            view: None,
            dialog: DialogHandle::default(),
            home,
            _subscriptions: subscriptions,
        }
    }

    /// The page it shows, or showed last.
    #[must_use]
    pub fn page(&self) -> &SettingsPage {
        &self.page
    }

    /// Whether it is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.dialog.is_open()
    }

    /// Opens it on the page it showed last. Open already, nothing changes.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            return;
        }
        self.read_rows(cx);
        if self.stores.gone(&self.page, cx) {
            self.page = SettingsPage::Section(self.page.section());
        }
        self.tree.update(cx, |tree, cx| tree.choose(&self.page.row(), cx));
        self.turn_to(self.page.clone(), window, cx);
        let (escaped, closed, focus) = (cx.weak_entity(), cx.weak_entity(), self.focus_handle(cx));
        let dialog = LargeDialog::new(text("settings.title"), text("settings.close"), cx.entity())
            .initial_focus(&focus)
            .on_escape(move |window, cx| {
                escaped
                    .update(cx, |dialog, cx| dialog.stop_searching(window, cx))
                    .unwrap_or(false)
            })
            .on_close(move |window, cx| {
                let _ = closed.update(cx, |dialog, cx| dialog.closed(window, cx));
            });
        self.dialog = open_large_dialog(window, cx, dialog);
    }

    /// Opens it on `page`, or turns to it when it is open, nothing searched for any more.
    pub fn open_page(&mut self, page: SettingsPage, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_searching(window, cx);
        if self.is_open() {
            self.tree.update(cx, |tree, cx| tree.choose(&page.row(), cx));
            self.turn_to(page, window, cx);
        } else {
            self.page = page;
            self.open(window, cx);
        }
    }

    /// Closes it, if it is open.
    pub fn close(&self, window: &mut Window, cx: &mut App) {
        self.dialog.close(window, cx);
    }

    /// What opens a page of `dialog`.
    #[must_use]
    pub fn opener(dialog: &Entity<Self>) -> OpenPage {
        let dialog = dialog.downgrade();
        Rc::new(move |page, window, cx| {
            let _ = dialog.update(cx, |dialog, cx| dialog.open_page(page, window, cx));
        })
    }

    /// Goes where `row` of the tree leads: its page, and the setting marked in it.
    fn go(&mut self, row: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = Place::of_row(row) else { return };
        if place.page != self.page {
            self.turn_to(place.page, window, cx);
        }
        self.found.update(cx, |found, cx| match place.setting {
            Some(setting) => found.show(setting, cx),
            None => found.clear(cx),
        });
    }

    /// What is typed changed: the tree shows what it finds, the best match chosen; the page stays
    /// when it finds nothing.
    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(results) = self.find(cx) else {
            self.stop_searching(window, cx);
            return;
        };
        self.show(results, cx);
        self.choose_best(window, cx);
    }

    /// Chooses the best match, and goes there; it is said, the focus being in the field. With none,
    /// nothing is marked in the page any more.
    fn choose_best(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let best = self.results.as_ref().and_then(|results| results.best.clone());
        let Some(best) = best else {
            self.found.update(cx, FoundState::clear);
            return;
        };
        self.tree.update(cx, |tree, cx| {
            tree.choose(&best, cx);
            tree.announce(cx);
        });
        self.go(&best, window, cx);
    }

    /// What the text typed finds now; none when there is none.
    fn find(&self, cx: &App) -> Option<Results> {
        let query = Query::new(&self.field.read(cx).value())?;
        Some(self.stores.search(&query, cx))
    }

    /// Shows `results` in the tree, what was chosen in it still so.
    fn show(&mut self, results: Results, cx: &mut Context<Self>) {
        if self.results.as_ref() != Some(&results) {
            let rows = results.rows.clone();
            self.tree.update(cx, |tree, cx| tree.set_filtered(Some(rows), cx));
            self.results = Some(results);
            cx.notify();
        }
    }

    /// Empties the search, every page back in the tree and the one shown chosen in it. Whether
    /// there was one.
    fn stop_searching(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.field.read(cx).value().is_empty() {
            self.field.update(cx, |field, cx| field.set_value("", window, cx));
        }
        if self.results.take().is_none() {
            return false;
        }
        self.found.update(cx, FoundState::clear);
        let page = self.page.row();
        self.tree.update(cx, |tree, cx| {
            tree.set_filtered(None, cx);
            tree.choose(&page, cx);
        });
        cx.notify();
        true
    }

    /// Shows `page`: its view is made, what it shows asked to the running engine.
    fn turn_to(&mut self, page: SettingsPage, window: &mut Window, cx: &mut Context<Self>) {
        // Its own: another page may have had the same setting marked.
        self.found = cx.new(|_| FoundState::new());
        let (stores, open, found) = (&self.stores, Self::opener(&cx.entity()), self.found.clone());
        let (connections, agents, providers) = (
            stores.connections.clone(),
            stores.agents.clone(),
            stores.providers.clone(),
        );
        self.view = Some(match &page {
            SettingsPage::Section(Section::Connections) => {
                cx.new(|cx| ConnectionsPage::new(connections, open, found, cx)).into()
            }
            SettingsPage::Connection(id) => cx
                .new(|cx| ConnectionPage::new(connections, id.clone(), found, cx))
                .into(),
            SettingsPage::Section(Section::Providers) => cx
                .new(|cx| ProvidersPage::new(providers, agents, found, window, cx))
                .into(),
            SettingsPage::Section(Section::Agents) => {
                let (app, data) = (stores.app.clone(), stores.data.clone());
                cx.new(|cx| AgentsPage::new(agents, app, data, open, found, cx)).into()
            }
            SettingsPage::Agent(id) => cx
                .new(|cx| AgentPage::new(agents, &providers, id.clone(), found, cx))
                .into(),
            SettingsPage::Section(Section::Appearance) => {
                let app = stores.app.clone();
                cx.new(|cx| AppearancePage::new(app, found, window, cx)).into()
            }
            SettingsPage::Section(Section::Notifications) => {
                let notices = stores.notices.clone();
                cx.new(|cx| NotificationsPage::new(notices, found, cx)).into()
            }
        });
        self.page = page;
        cx.notify();
    }

    /// The stores changed: the tree and the search say what they say, and a page that is gone gives
    /// way to its section. Closed, nothing shows them: they are read as it opens, not at each round
    /// of the engine.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() {
            return;
        }
        let gone = self.stores.gone(&self.page, cx);
        self.read_rows(cx);
        if let Some(results) = self.find(cx) {
            let found_nothing = self.results.as_ref().is_some_and(|before| before.best.is_none());
            self.show(results, cx);
            // What was chosen is no longer found, or something is at last.
            if !gone && (found_nothing || !self.tree.read(cx).shows_chosen()) {
                self.choose_best(window, cx);
            }
        }
        if gone {
            self.stop_searching(window, cx);
            let section = SettingsPage::Section(self.page.section());
            self.tree.update(cx, |tree, cx| tree.choose(&section.row(), cx));
            self.turn_to(section, window, cx);
        }
    }

    /// The tree has the pages there are now.
    fn read_rows(&self, cx: &mut Context<Self>) {
        let rows = self.stores.rows(cx);
        self.tree.update(cx, |tree, cx| tree.set_rows(rows, cx));
    }

    /// It closed: its page is made again when it opens.
    fn closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = None;
        self.stop_searching(window, cx);
        if window.focused(cx).is_none() {
            window.focus(&self.home, cx);
        }
        cx.notify();
    }
}

impl SettingsDialog {
    /// The search field, over the tree of what it finds, or of every page.
    fn navigation(&self) -> impl IntoElement {
        let (up, down) = (self.tree.clone(), self.tree.clone());
        let field = Input::new("settings-search", &self.field, text("settings.search"))
            .role(Role::SearchInput)
            .leading_icon(IconName::Search)
            .cleanable(true)
            .on_up(move |_, cx| up.update(cx, TreeState::choose_previous))
            .on_down(move |_, cx| down.update(cx, TreeState::choose_next));
        let nothing = self.results.as_ref().is_some_and(|results| results.rows.is_empty());
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(Space::Sm)
            .p(Space::Sm)
            .child(
                div()
                    .id("settings-search-landmark")
                    .role(Role::Search)
                    .aria_label(text("settings.search"))
                    .flex_none()
                    .child(field),
            )
            .child(if nothing {
                div()
                    .id("settings-search-none")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(text("settings.search.none"))
                    .px(Space::Sm)
                    .child(Label::secondary(text("settings.search.none")))
                    .into_any_element()
            } else {
                Tree::new("settings-tree", text("settings.tree"), &self.tree).into_any_element()
            })
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.stores.page_name(&self.page, cx);
        div()
            .size_full()
            .flex()
            .child(
                // In a narrow window, narrower down to a sidebar; then only the page gives way.
                div()
                    .w(Width::Dock)
                    .min_w(Width::Sidebar)
                    .h_full()
                    .child(self.navigation()),
            )
            .child(Separator::vertical().id("settings-divider"))
            .child(
                div()
                    .flex_auto()
                    .w(Width::Dialog)
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("settings-page-title")
                            .test_support()
                            .role(Role::Heading)
                            .aria_label(name.clone())
                            .flex_none()
                            .px(Space::Xl)
                            .pt(Space::Lg)
                            .child(
                                Label::new(name)
                                    .typography(Typography::Lg)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            ),
                    )
                    .child(div().flex_1().min_h_0().children(self.view.clone())),
            )
    }
}
