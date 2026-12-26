//! A page of the settings: the connections, one connection (its account and feeds), the
//! appearance (in `appearance_page`), or the notifications (in `notifications_page`). The others are
//! views of their own (`pages`).

use std::rc::Rc;

use gargouille_engine::ConnectionCheck;
use gargouille_model::Timestamp;
use gargouille_source::{Account, Auth, ConnectionConfig, DefaultView, FeedConfig, Scopes};
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Button, ButtonVariant, DropdownMenu, Empty, FoundState, IconName, Item, ItemGroup, ItemSize, Label, Menu, MenuItem,
    SourceMark, Switch, Tag, TagVariant,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use super::components::{column, eid, form_section, frame, note, page, problem_line, surface};
use super::setting::Setting;
use super::{
    OpenPage, Section, Settings, SettingsPage, add_connection, add_feed, confirm_remove, confirm_remove_write_token,
    host, write_token,
};
use crate::shared_notifications::SharedNotifications;
use crate::state::{AccountCheck, ConnectionsStore, TokenKept};
use crate::tell::told;
use crate::text;

/// A page of the settings, drawn from the shared [`Settings`].
pub struct SettingsPageView {
    pub(super) settings: Entity<Settings>,
    connections: Entity<ConnectionsStore>,
    page: SettingsPage,
    pub(super) open: OpenPage,
    /// The setting a search found, marked in the page.
    pub(super) found: Entity<FoundState>,
    _settings: Subscription,
    /// The Notifications page follows its settings, a pause, what the desktop allows.
    _notices: Option<Subscription>,
    /// The Appearance page: its selects.
    pub(super) appearance: Option<super::appearance_page::AppearanceSelects>,
}

impl std::fmt::Debug for SettingsPageView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsPageView")
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

impl SettingsPageView {
    /// The page `page` of `settings`; its rows open other pages through `open`, the setting
    /// `found` says is marked.
    pub fn new(
        settings: Entity<Settings>,
        page: SettingsPage,
        open: OpenPage,
        found: Entity<FoundState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&settings, |_, _, cx| cx.notify());
        let notices = (page == SettingsPage::Section(Section::Notifications))
            .then(|| SharedNotifications::global(cx))
            .flatten()
            .map(|notices| cx.observe(&notices, |_, _, cx| cx.notify()));
        let appearance = (page == SettingsPage::Section(Section::Appearance))
            .then(|| super::appearance_page::AppearanceSelects::new(&settings, window, cx));
        Self {
            connections: settings.read(cx).connections.clone(),
            settings,
            page,
            open,
            found,
            _settings: observe,
            _notices: notices,
            appearance,
        }
    }
}

/// A connection's write token.
const WRITE_TOKEN: Setting = Setting::new("write-token-row", "settings.write_token", "settings.write_token.words");
/// What is read from a connection.
const FEEDS: Setting = Setting::new("feeds-setting", "settings.feeds", "settings.feeds.words");
/// The views a connection gives.
const VIEWS: Setting = Setting::new(
    "views-setting",
    "settings.default_views",
    "settings.default_views.words",
);

/// The settings of `connection`'s page, in its order: those it has.
pub(super) fn settings_of(connections: &ConnectionsStore, connection: &ConnectionConfig) -> Vec<Setting> {
    let write = takes_write_token(connections, connection).then_some(WRITE_TOKEN);
    let views = default_views(connections, connection).map(|_| VIEWS);
    write.into_iter().chain([FEEDS]).chain(views).collect()
}

/// Whether `connection` acts with a token of its own when it has one: its kind acts, and it signs
/// in with a token.
fn takes_write_token(connections: &ConnectionsStore, connection: &ConnectionConfig) -> bool {
    connection.auth == Auth::Token && connections.kind_of(connection).is_some_and(|kind| kind.writes())
}

/// The views `connection` gives with no setup; none when its kind gives none, or it has no
/// account.
fn default_views(connections: &ConnectionsStore, connection: &ConnectionConfig) -> Option<&'static [DefaultView]> {
    let views = connections.kind_of(connection)?.default_views();
    (!views.is_empty() && connection.auth != Auth::None).then_some(views)
}

/// What a token may do, at the end of its row: "Can write", "Read only", or that a fine-grained
/// token does not list its scopes; nothing when the source does not say.
fn access(account: &Account) -> Option<SharedString> {
    match (account.can_write(), &account.scopes) {
        (Some(true), _) => Some(text("settings.access.write")),
        (Some(false), _) => Some(text("settings.access.read")),
        (None, Scopes::FineGrained) => Some(text("settings.access.fine_grained")),
        (None, _) => None,
    }
}

/// What a connection may do, with the token it acts with: its write token when one is stored
/// (one that failed cannot act), else its read token.
fn connection_access(check: &ConnectionCheck) -> Option<SharedString> {
    match &check.write {
        Some(Ok(write)) => access(write),
        Some(Err(_)) => Some(text("settings.access.read")),
        None => access(&check.read),
    }
}

/// The scopes a token lacks, said in its row: "missing repo"; nothing when it lacks none.
pub(super) fn missing(scopes: &[String]) -> Option<String> {
    (!scopes.is_empty()).then(|| rust_i18n::t!("settings.scopes.missing", scopes = scopes.join(", ")).into_owned())
}

/// How long ago `at` was, said of a test: "tested just now", "tested 3 min ago".
fn tested(at: Timestamp, now: Timestamp) -> SharedString {
    let minutes = (now.0 - at.0).max(0) / 60_000;
    let line = match minutes {
        0 => rust_i18n::t!("settings.tested.now").into_owned(),
        1..=59 => rust_i18n::t!("settings.tested.minutes", minutes = minutes).into_owned(),
        _ => rust_i18n::t!("settings.tested.hours", hours = minutes / 60).into_owned(),
    };
    line.into()
}

/// What a feed reads, in a few words: "Notifications of the last 14 days", "Project board
/// acme/3, by Status", "Issues matching is:open assignee:@me"; its kind's label (`label`) when its options say nothing more.
pub(crate) fn feed_about(feed: &FeedConfig, label: &str) -> SharedString {
    let option = |name: &str| {
        feed.options
            .get(name)
            .map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned))
    };
    let line = if let Some(days) = option("days") {
        rust_i18n::t!("settings.feed.about.days", kind = label, days = days)
    } else if let (Some(owner), Some(number)) = (option("owner"), option("number")) {
        if let Some(status) = option("status_field") {
            rust_i18n::t!(
                "settings.feed.about.project_by",
                owner = owner,
                number = number,
                status = status
            )
        } else {
            rust_i18n::t!("settings.feed.about.project", owner = owner, number = number)
        }
    } else if let Some(query) = option("query") {
        rust_i18n::t!("settings.feed.about.query", query = query)
    } else if let Some(search) = option("search") {
        rust_i18n::t!("settings.feed.about.query", query = search)
    } else if let Some(filter) = option("filter") {
        rust_i18n::t!("settings.feed.about.filter", filter = filter)
    } else if let Some(board) = option("board") {
        rust_i18n::t!("settings.feed.about.board", board = board)
    } else {
        return label.to_owned().into();
    };
    line.into_owned().into()
}

/// A feed's name: the one the user gave it, or its id.
pub(super) fn feed_name(feed: &FeedConfig) -> String {
    feed.name.clone().unwrap_or_else(|| feed.id.clone())
}

impl SettingsPageView {
    /// The connections: kind, host, account and feeds, what each can do; a problem in its row.
    fn connections(&self, connections: &ConnectionsStore, cx: &App) -> AnyElement {
        if let Some(error) = connections.unreadable() {
            return Empty::new(
                "settings-unreadable",
                IconName::CircleAlert,
                text("settings.unreadable"),
            )
            .description(error.clone())
            .into_any_element();
        }
        let all = connections.all();
        let list = if all.is_empty() {
            Label::secondary(text("settings.none"))
                .id("connections-none")
                .into_any_element()
        } else {
            let rows = all.iter().fold(
                ItemGroup::new("connections", text("settings.section.connections")),
                |group, connection| group.item(self.connection_row(connections, connection, cx)),
            );
            surface("connections", text("settings.section.connections"), rows, cx)
        };
        let entity = self.connections.clone();
        page(
            "connections-page",
            text("settings.section.connections"),
            &self.found,
            [column()
                .gap(Space::Md)
                .child(list)
                .child(
                    div().flex().child(
                        Button::new("add-connection", text("settings.add.open"))
                            .leading_icon(IconName::Plus)
                            .on_click(move |_, window, cx| add_connection(&entity, window, cx)),
                    ),
                )
                .into_any_element()],
        )
        .into_any_element()
    }

    /// One connection's row; a click opens its page.
    fn connection_row(&self, connections: &ConnectionsStore, connection: &ConnectionConfig, cx: &App) -> Item {
        let id = connection.id.as_str();
        let host = host(&connection.url);
        let public = connection.auth == Auth::None;
        let open = {
            let (open, id) = (Rc::clone(&self.open), id.to_owned());
            move |window: &mut Window, cx: &mut App| open(SettingsPage::Connection(id.clone()), window, cx)
        };
        let open = Rc::new(open);
        let item = Item::new(eid("connection", id))
            .size(ItemSize::Sm)
            .title(host.clone())
            .on_click({
                let open = Rc::clone(&open);
                move |_, window, cx| open(window, cx)
            })
            .context_menu(self.connection_menu(connection, true));
        let item = match connections.kind_of(connection) {
            Some(kind) => item.media(SourceMark::new(eid("connection-mark", id), kind.identity())),
            None => item,
        };
        let item = if let Some(problem) = connections.problem(id, cx) {
            let item = item.description_element(problem_line(eid("connection-problem", id), problem, cx));
            if public {
                item
            } else {
                let (entity, key) = (self.connections.clone(), id.to_owned());
                item.action(
                    Button::new(eid("connection-fix", id), text("settings.token.replace"))
                        .size(ControlSize::Sm)
                        .on_click(move |_, window, cx| {
                            // The button's, not the row's: the connection's page stays closed.
                            cx.stop_propagation();
                            super::replace_token(&entity, &key, window, cx);
                        }),
                )
            }
        } else {
            let check = connections.check_of(id);
            let who: Option<SharedString> = if public {
                Some(text("settings.account.none"))
            } else if let Some(AccountCheck::Signed { check, .. }) = check {
                Some(check.read.login.clone().into())
            } else {
                None
            };
            let feeds: Vec<String> = connections.feeds_of(id).map(feed_name).collect();
            let feeds: SharedString = if feeds.is_empty() {
                text("settings.feeds.none.short")
            } else {
                feeds.join(", ").into()
            };
            let about: SharedString = match who {
                Some(who) => format!("{who} · {feeds}").into(),
                None => feeds,
            };
            let item = item.description(about);
            let can = match check {
                _ if public => Some(text("settings.access.read")),
                Some(AccountCheck::Signed { check, .. }) => connection_access(check),
                _ => None,
            };
            match can {
                Some(can) => item.action(note(eid("connection-access", id), can)),
                None => item,
            }
        };
        item.action(
            Button::icon(
                eid("connection-open", id),
                IconName::ChevronRight,
                rust_i18n::t!("settings.connection.open", connection = host).into_owned(),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| {
                // Opened once: not again by the row.
                cx.stop_propagation();
                open(window, cx);
            }),
        )
    }

    /// What can be done to `connection`, from its row's menu (`row`) or its account's.
    fn connection_menu(
        &self,
        connection: &ConnectionConfig,
        row: bool,
    ) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
        let connections = self.connections.clone();
        let id = connection.id.clone();
        let token = connection.auth == Auth::Token;
        move |_, _| {
            let mut menu = Menu::new();
            // Without an account there is nobody to sign in as: nothing to test.
            if row && token {
                let (connections, id) = (connections.clone(), id.clone());
                menu = menu.item(MenuItem::new(text("settings.check")).on_click(move |_, _, cx| {
                    connections.update(cx, |connections, cx| connections.check(&id, cx));
                }));
            }
            if token {
                let (connections, id) = (connections.clone(), id.clone());
                menu = menu.item(
                    MenuItem::new(text("settings.token.replace")).on_click(move |_, window, cx| {
                        super::replace_token(&connections, &id, window, cx);
                    }),
                );
            }
            if row {
                let (connections, id) = (connections.clone(), id.clone());
                menu = menu.item(MenuItem::new(text("settings.feed.add")).on_click(move |_, window, cx| {
                    add_feed(&connections, &id, window, cx);
                }));
            }
            let (connections, id) = (connections.clone(), id.clone());
            menu.separator().item(
                MenuItem::new(text(if row {
                    "settings.remove.open"
                } else {
                    "settings.remove.connection"
                }))
                .destructive()
                .on_click(move |_, window, cx| confirm_remove(&connections, &id, window, cx)),
            )
        }
    }

    /// One connection: its account, then its feeds.
    fn connection(&self, connections: &ConnectionsStore, id: &str, cx: &App) -> AnyElement {
        let Some(connection) = connections.get(id) else {
            return Empty::new("connection-gone", IconName::Plug, text("settings.connection.gone")).into_any_element();
        };
        let host = host(&connection.url);
        let account =
            ItemGroup::new("account", text("settings.account")).item(self.account_row(connections, connection, cx));
        let account = match self.write_token_row(connections, connection, cx) {
            Some(row) => account.item(row),
            None => account,
        };
        let feeds = self.feed_rows(connections, connection, cx);
        let views = self.default_view_rows(connections, connection, cx).map(|rows| {
            let section = form_section(
                "views-section",
                VIEWS.title(),
                column()
                    .gap(Space::Md)
                    .child(Label::secondary(text("settings.default_views.description")))
                    .child(rows),
            );
            VIEWS.part(&self.found, section).into_any_element()
        });
        let (entity, key) = (self.connections.clone(), id.to_owned());
        page(
            "connection-page",
            host,
            &self.found,
            [
                Some(form_section(
                    "account-section",
                    text("settings.account"),
                    surface("account", text("settings.account"), account, cx),
                )),
                Some(
                    FEEDS
                        .part(
                            &self.found,
                            form_section(
                                "feeds-section",
                                FEEDS.title(),
                                column().gap(Space::Md).child(feeds).child(
                                    div().flex().child(
                                        Button::new("add-feed", text("settings.feed.add"))
                                            .leading_icon(IconName::Plus)
                                            .on_click(move |_, window, cx| add_feed(&entity, &key, window, cx)),
                                    ),
                                ),
                            ),
                        )
                        .into_any_element(),
                ),
                views,
            ]
            .into_iter()
            .flatten(),
        )
        .into_any_element()
    }

    /// A connection's account: who it signs in as and how, whether it can act; testing it, and
    /// its menu.
    fn account_row(&self, connections: &ConnectionsStore, connection: &ConnectionConfig, cx: &App) -> Item {
        let id = connection.id.as_str();
        let host = host(&connection.url);
        let public = connection.auth == Auth::None;
        let check = connections.check_of(id);
        let source = connections.kind_of(connection).map(|kind| kind.identity());
        let how = if public {
            text("settings.account.none")
        } else {
            match connections.token_of(id) {
                Some(TokenKept::Missing) => text("settings.token.missing"),
                _ => text("settings.token.stored"),
            }
        };
        let title: SharedString = match check {
            Some(AccountCheck::Signed { check, .. }) => check.read.login.clone().into(),
            _ if public => text("settings.account.public"),
            _ => host.clone().into(),
        };
        let mut about = vec![host.clone(), how.to_string()];
        if let Some(AccountCheck::Signed { check, at }) = check {
            about.push(tested(*at, Timestamp::now()).to_string());
            // What it lacks to act matters only while it is the token acting.
            let mut lacks = check.read.missing_to_read.clone();
            if check.write.is_none() {
                lacks.extend(check.read.missing_to_write.iter().cloned());
            }
            about.extend(missing(&lacks));
        }
        let row = Item::new("account-row").size(ItemSize::Sm).title(title);
        let row = match source {
            Some(source) => row.media(SourceMark::new("account-mark", source)),
            None => row,
        };
        let row = match (connections.problem(id, cx), check) {
            (Some(problem), _) => row.description_element(problem_line("account-problem".into(), problem, cx)),
            (None, Some(AccountCheck::Failed(error))) => {
                row.description_element(problem_line("account-problem".into(), error.clone(), cx))
            }
            (None, Some(AccountCheck::Checking)) => row.description(text("settings.check.checking")),
            (None, Some(AccountCheck::Signed { check, .. })) if !check.unreadable.is_empty() => row
                .description_element(problem_line(
                    "account-problem".into(),
                    check.unreadable.join(" · ").into(),
                    cx,
                )),
            _ => row.description(about.join(" · ")),
        };
        let row = match check {
            Some(AccountCheck::Signed { check, .. }) => match access(&check.read) {
                Some(access) => row.action(note("account-access".into(), access)),
                None => row,
            },
            _ if public => row.action(note("account-access".into(), text("settings.access.read"))),
            _ => row,
        };
        // Without an account there is nobody to sign in as: nothing to test.
        let row = if public {
            row
        } else {
            let (entity, key) = (self.connections.clone(), id.to_owned());
            row.action(
                Button::new("account-test", text("settings.check"))
                    .size(ControlSize::Sm)
                    .loading(matches!(check, Some(AccountCheck::Checking)))
                    .on_click(move |_, _, cx| entity.update(cx, |connections, cx| connections.check(&key, cx))),
            )
        };
        row.action(DropdownMenu::new(
            Button::icon("account-more", IconName::Ellipsis, text("settings.more"))
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            self.connection_menu(connection, false),
        ))
    }

    /// A connection's write token, when its kind acts and it signs in with a token: none (it acts
    /// with its read token) or kept, and what its last test said; adding, replacing or removing
    /// it. The token itself is never shown.
    fn write_token_row(&self, connections: &ConnectionsStore, connection: &ConnectionConfig, cx: &App) -> Option<Item> {
        let id = connection.id.as_str();
        if !takes_write_token(connections, connection) {
            return None;
        }
        let stored = connections.has_write_token(id);
        let row = WRITE_TOKEN.row(&self.found).media(IconName::Pencil);
        let check = connections.check_of(id);
        let written = match check {
            Some(AccountCheck::Signed { check, .. }) if stored => check.write.as_ref(),
            _ => None,
        };
        let row = match (stored, written, check) {
            (false, _, _) => row.description(text("settings.write_token.none")),
            (true, Some(Ok(account)), _) => {
                let mut about = vec![account.login.clone(), text("settings.token.stored").to_string()];
                // Only what acting needs: reading is the read token's.
                about.extend(missing(&account.missing_to_write));
                let row = row.description(about.join(" · "));
                match access(account) {
                    Some(access) => row.action(note("write-token-access".into(), access)),
                    None => row,
                }
            }
            (true, Some(Err(error)), _) => {
                row.description_element(problem_line("write-token-problem".into(), error.clone().into(), cx))
            }
            (true, None, Some(AccountCheck::Checking)) => row.description(text("settings.check.checking")),
            (true, None, _) => row.description(text("settings.write_token.stored")),
        };
        let (entity, key) = (self.connections.clone(), id.to_owned());
        let open = move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            write_token(&entity, &key, window, cx);
        };
        if !stored {
            return Some(
                row.action(
                    Button::new("write-token-add", text("settings.write_token.add"))
                        .size(ControlSize::Sm)
                        .on_click(open),
                ),
            );
        }
        let (entity, key) = (self.connections.clone(), id.to_owned());
        let menu = move |_: &mut Window, _: &mut App| {
            let (entity, key) = (entity.clone(), key.clone());
            Menu::new().item(
                MenuItem::new(text("settings.write_token.remove"))
                    .destructive()
                    .on_click(move |_, window, cx| confirm_remove_write_token(&entity, &key, window, cx)),
            )
        };
        Some(
            row.action(
                Button::new("write-token-replace", text("settings.write_token.replace"))
                    .size(ControlSize::Sm)
                    .on_click(open),
            )
            .action(DropdownMenu::new(
                Button::icon("write-token-more", IconName::Ellipsis, text("settings.more"))
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
                menu.clone(),
            ))
            .context_menu(menu),
        )
    }

    /// A connection's default views (#420), each with its switch: shown, or hidden. `None` when
    /// it has none: its kind gives none, or it has no account.
    fn default_view_rows(
        &self,
        connections: &ConnectionsStore,
        connection: &ConnectionConfig,
        cx: &App,
    ) -> Option<AnyElement> {
        let views = default_views(connections, connection)?;
        let rows = views.iter().fold(
            ItemGroup::new("default-views", text("settings.default_views")),
            |group, view| {
                let shown = !connection.hidden_views.iter().any(|hidden| hidden == view.id);
                let (connections, id, name) = (self.connections.clone(), connection.id.clone(), view.id);
                group.item(
                    Item::new(eid("default-view-row", view.id))
                        .size(ItemSize::Sm)
                        .title(view.name)
                        .action(
                            Switch::new(eid("default-view", view.id), view.name)
                                .label_hidden(true)
                                .checked(shown)
                                .on_change(move |on, window, cx| {
                                    let hidden = connections
                                        .update(cx, |connections, cx| connections.set_view_hidden(&id, name, !*on, cx));
                                    told(hidden, window, cx);
                                }),
                        ),
                )
            },
        );
        Some(surface("default-views", text("settings.default_views"), rows, cx))
    }

    /// A connection's feeds: what each reads, or what went wrong reading it; its menu.
    fn feed_rows(&self, connections: &ConnectionsStore, connection: &ConnectionConfig, cx: &App) -> AnyElement {
        let id = connection.id.as_str();
        let kinds = connections
            .kind_of(connection)
            .map_or(&[][..], |kind| kind.feed_kinds());
        let errors = connections.feed_errors(cx);
        let feeds: Vec<&FeedConfig> = connections.feeds_of(id).collect();
        if feeds.is_empty() {
            Label::secondary(text("settings.feeds.none"))
                .id("feeds-none")
                .into_any_element()
        } else {
            let rows = feeds
                .into_iter()
                .fold(ItemGroup::new("feeds", text("settings.feeds")), |group, feed| {
                    let known = kinds.iter().find(|kind| kind.id == feed.kind);
                    let label = known.map_or(feed.kind.as_str(), |kind| kind.label);
                    // Where it goes: the inbox, or views only (#418).
                    let about = match known {
                        Some(kind) => rust_i18n::t!(
                            "settings.feed.about.goes",
                            about = feed_about(feed, label),
                            goes = text(if kind.event {
                                "settings.feed.goes.events.short"
                            } else {
                                "settings.feed.goes.list.short"
                            })
                        )
                        .into_owned()
                        .into(),
                        None => feed_about(feed, label),
                    };
                    let experimental = known.and_then(|kind| kind.experimental);
                    let name = feed_name(feed);
                    let row = Item::new(eid("feed", &feed.id)).size(ItemSize::Sm).title(name.clone());
                    let row = match errors.get(&feed.id) {
                        Some(error) => row.description_element(problem_line(
                            eid("feed-problem", &feed.id),
                            error.clone().into(),
                            cx,
                        )),
                        None => row.description(match experimental {
                            Some(why) => format!("{about} · {why}").into(),
                            None => about,
                        }),
                    };
                    let row = match experimental {
                        Some(_) => row.action(
                            Tag::new(eid("feed-experimental", &feed.id), text("settings.feed.experimental"))
                                .variant(TagVariant::Warning)
                                .size(ControlSize::Sm),
                        ),
                        None => row,
                    };
                    let menu = {
                        let (connections, feed) = (self.connections.clone(), feed.id.clone());
                        move |_: &mut Window, _: &mut App| {
                            let (connections, feed) = (connections.clone(), feed.clone());
                            Menu::new().item(MenuItem::new(text("settings.remove")).destructive().on_click(
                                move |_, window, cx| {
                                    let removed =
                                        connections.update(cx, |connections, cx| connections.remove_feed(&feed, cx));
                                    told(removed, window, cx);
                                },
                            ))
                        }
                    };
                    group.item(
                        row.action(DropdownMenu::new(
                            Button::icon(
                                eid("feed-more", &feed.id),
                                IconName::Ellipsis,
                                rust_i18n::t!("settings.feed.more", feed = name).into_owned(),
                            )
                            .variant(ButtonVariant::Ghost)
                            .size(ControlSize::Sm),
                            menu.clone(),
                        ))
                        .context_menu(menu),
                    )
                });
            surface("feeds", text("settings.feeds"), rows, cx)
        }
    }
}

impl Render for SettingsPageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.read(cx);
        let connections = self.connections.read(cx);
        let content = match &self.page {
            SettingsPage::Section(Section::Connections) => self.connections(connections, cx),
            SettingsPage::Connection(id) => self.connection(connections, id, cx),
            // Views of their own (`SettingsDialog`).
            SettingsPage::Section(Section::Providers | Section::Agents) | SettingsPage::Agent(_) => {
                div().into_any_element()
            }
            SettingsPage::Section(Section::Notifications) => super::notifications_page::notifications(&self.found, cx),
            SettingsPage::Section(Section::Appearance) => self.appearance.as_ref().map_or_else(
                || div().into_any_element(),
                |selects| super::appearance_page::appearance(settings, selects, &self.found, cx),
            ),
        };
        frame(content)
    }
}

#[cfg(test)]
mod tests {
    use gargouille_source::FeedConfig;

    use super::*;

    /// A feed with `options`, as `sources.toml` writes them.
    fn feed(options: &str) -> FeedConfig {
        toml::from_str(&format!("id = \"f\"\nconnection = \"c\"\nkind = \"k\"\n{options}")).unwrap()
    }

    #[test]
    fn a_feed_says_what_it_reads_from_its_options() {
        assert_eq!(
            feed_about(&feed("days = 14"), "Notifications"),
            "Notifications of the last 14 days"
        );
        assert_eq!(
            feed_about(
                &feed("owner = \"acme\"\nnumber = 3\nstatus_field = \"Status\""),
                "A project's board"
            ),
            "Project board acme/3, by Status"
        );
        assert_eq!(feed_about(&feed(""), "To-do items"), "To-do items");
        assert_eq!(
            feed_about(&feed("search = \"is:open assignee:@me\""), "An issue search"),
            "Issues matching is:open assignee:@me"
        );
        assert_eq!(
            feed_about(&feed(""), "Merge requests assigned to you"),
            "Merge requests assigned to you",
            "a feed without options says what it is"
        );
    }

    #[test]
    fn a_test_says_how_long_ago_it_was() {
        let now = Timestamp(3 * 3_600_000);
        assert_eq!(tested(now, now), "tested just now");
        assert_eq!(tested(Timestamp(now.0 - 5 * 60_000), now), "tested 5 min ago");
        assert_eq!(tested(Timestamp(0), now), "tested 3 h ago");
    }
}
