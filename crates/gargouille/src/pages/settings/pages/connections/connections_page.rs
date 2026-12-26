//! The Connections page: each connection, who it signs in as, what it reads and may do, or what is
//! wrong with it.

use std::rc::Rc;

use gargouille_source::{Auth, ConnectionConfig};
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Button, ButtonVariant, Empty, FoundState, IconName, Item, ItemGroup, ItemSize, Label, Menu, MenuItem, SourceMark,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use super::add_connection::add_connection;
use super::add_feed::add_feed;
use super::remove::confirm_remove;
use super::token::replace_token;
use super::words::{connection_access, feed_name};
use crate::pages::settings::components::{column, eid, frame, host, note, page, problem_line, surface};
use crate::pages::settings::{OpenPage, SettingsPage};
use crate::state::{AccountCheck, ConnectionsStore};
use crate::text;

/// The page of the connections.
pub(in crate::pages::settings) struct ConnectionsPage {
    connections: Entity<ConnectionsStore>,
    /// Opens a connection's own page.
    open: OpenPage,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: Subscription,
}

impl ConnectionsPage {
    /// The page of `connections`; a row opens its connection's page through `open`. Who each signs
    /// in as is asked, once per engine. The setting `found` says is marked.
    pub(in crate::pages::settings) fn new(
        connections: Entity<ConnectionsStore>,
        open: OpenPage,
        found: Entity<FoundState>,
        cx: &mut Context<Self>,
    ) -> Self {
        connections.update(cx, |connections, cx| connections.check_once(None, cx));
        Self {
            _changes: cx.observe(&connections, |_, connections, cx| {
                // Another engine was not asked yet.
                connections.update(cx, |connections, cx| connections.check_once(None, cx));
                cx.notify();
            }),
            connections,
            open,
            found,
        }
    }
}

impl Render for ConnectionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(error) = self.connections.read(cx).unreadable() {
            return frame(
                Empty::new(
                    "settings-unreadable",
                    IconName::CircleAlert,
                    text("settings.unreadable"),
                )
                .description(error.clone()),
            );
        }
        frame(page(
            "connections-page",
            text("settings.section.connections"),
            &self.found,
            [connections_section(&self.connections, &self.open, cx)],
        ))
    }
}

/// The connections, and adding one.
fn connections_section(connections: &Entity<ConnectionsStore>, open: &OpenPage, cx: &App) -> AnyElement {
    let all = connections.read(cx).all();
    let list = if all.is_empty() {
        Label::secondary(text("settings.none"))
            .id("connections-none")
            .into_any_element()
    } else {
        let rows = all.iter().fold(
            ItemGroup::new("connections", text("settings.section.connections")),
            |group, connection| group.item(connection_row(connections, connection, open, cx)),
        );
        surface("connections", text("settings.section.connections"), rows, cx)
    };
    let add = connections.clone();
    column()
        .gap(Space::Md)
        .child(list)
        .child(
            div().flex().child(
                Button::new("add-connection", text("settings.add.open"))
                    .leading_icon(IconName::Plus)
                    .on_click(move |_, window, cx| add_connection(&add, window, cx)),
            ),
        )
        .into_any_element()
}

/// One connection's row; a click opens its page.
fn connection_row(
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    open: &OpenPage,
    cx: &App,
) -> Item {
    let store = connections.read(cx);
    let id = connection.id.as_str();
    let host = host(&connection.url);
    let public = connection.auth == Auth::None;
    let open = {
        let (open, id) = (Rc::clone(open), id.to_owned());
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
        .context_menu(connection_menu(connections, connection, true));
    let item = match store.kind_of(connection) {
        Some(kind) => item.media(SourceMark::new(eid("connection-mark", id), kind.identity())),
        None => item,
    };
    let item = if let Some(problem) = store.problem(id, cx) {
        let item = item.description_element(problem_line(eid("connection-problem", id), problem, cx));
        if public {
            item
        } else {
            let (entity, key) = (connections.clone(), id.to_owned());
            item.action(
                Button::new(eid("connection-fix", id), text("settings.token.replace"))
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| {
                        // The button's, not the row's: the connection's page stays closed.
                        cx.stop_propagation();
                        replace_token(&entity, &key, window, cx);
                    }),
            )
        }
    } else {
        let check = store.check_of(id);
        let who: Option<SharedString> = if public {
            Some(text("settings.account.none"))
        } else if let Some(AccountCheck::Signed { check, .. }) = check {
            Some(check.read.login.clone().into())
        } else {
            None
        };
        let feeds: Vec<String> = store.feeds_of(id).map(feed_name).collect();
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
pub(super) fn connection_menu(
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    row: bool,
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let connections = connections.clone();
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
                    replace_token(&connections, &id, window, cx);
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
