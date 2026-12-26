//! One connection's page: its account and what its tokens may do, what is read from it, and the
//! views it gives.

use gargouille_model::Timestamp;
use gargouille_source::{Auth, ConnectionConfig, DefaultView, FeedConfig};
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Button, ButtonVariant, DropdownMenu, Empty, FoundState, IconName, Item, ItemGroup, ItemSize, Label, Menu, MenuItem,
    SourceMark, Switch, Tag, TagVariant,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use super::add_feed::add_feed;
use super::connections_page::connection_menu;
use super::remove::confirm_remove_write_token;
use super::token::write_token;
use super::words::{access, feed_about, feed_name, missing, tested};
use crate::pages::settings::components::{column, eid, form_section, frame, host, note, page, problem_line, surface};
use crate::pages::settings::setting::Setting;
use crate::parts::tell::told;
use crate::state::{AccountCheck, ConnectionsStore, TokenKept};
use crate::text;

/// The page of one connection.
pub(in crate::pages::settings) struct ConnectionPage {
    id: String,
    connections: Entity<ConnectionsStore>,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: Subscription,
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
pub(in crate::pages::settings) fn settings_of(store: &ConnectionsStore, connection: &ConnectionConfig) -> Vec<Setting> {
    let write = takes_write_token(store, connection).then_some(WRITE_TOKEN);
    let views = default_views(store, connection).map(|_| VIEWS);
    write.into_iter().chain([FEEDS]).chain(views).collect()
}

/// Whether `connection` acts with a token of its own when it has one: its kind acts, and it signs
/// in with a token.
fn takes_write_token(store: &ConnectionsStore, connection: &ConnectionConfig) -> bool {
    connection.auth == Auth::Token && store.kind_of(connection).is_some_and(|kind| kind.writes())
}

/// The views `connection` gives with no setup; none when its kind gives none, or it has no
/// account.
fn default_views(store: &ConnectionsStore, connection: &ConnectionConfig) -> Option<&'static [DefaultView]> {
    let views = store.kind_of(connection)?.default_views();
    (!views.is_empty() && connection.auth != Auth::None).then_some(views)
}

impl ConnectionPage {
    /// The page of `connections`' connection `id`. Who it signs in as is asked, once per engine.
    /// The setting `found` says is marked.
    pub(in crate::pages::settings) fn new(
        connections: Entity<ConnectionsStore>,
        id: String,
        found: Entity<FoundState>,
        cx: &mut Context<Self>,
    ) -> Self {
        connections.update(cx, |connections, cx| connections.check_once(Some(&id), cx));
        Self {
            _changes: cx.observe(&connections, |page, connections, cx| {
                // Another engine was not asked yet.
                connections.update(cx, |connections, cx| connections.check_once(Some(&page.id), cx));
                cx.notify();
            }),
            id,
            connections,
            found,
        }
    }
}

impl Render for ConnectionPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (connections, found) = (&self.connections, &self.found);
        let Some(connection) = connections.read(cx).get(&self.id) else {
            return frame(Empty::new(
                "connection-gone",
                IconName::Plug,
                text("settings.connection.gone"),
            ));
        };
        let sections = [
            Some(account_section(connections, connection, found, cx)),
            Some(feeds_section(connections, connection, found, cx)),
            views_section(connections, connection, found, cx),
        ];
        frame(page(
            "connection-page",
            host(&connection.url),
            found,
            sections.into_iter().flatten(),
        ))
    }
}

/// Who `connection` signs in as, and the token it acts with.
fn account_section(
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    found: &Entity<FoundState>,
    cx: &App,
) -> AnyElement {
    let account = ItemGroup::new("account", text("settings.account")).item(account_row(connections, connection, cx));
    let account = match write_token_row(connections, connection, found, cx) {
        Some(row) => account.item(row),
        None => account,
    };
    form_section(
        "account-section",
        text("settings.account"),
        surface("account", text("settings.account"), account, cx),
    )
}

/// What is read from `connection`; adding a feed.
fn feeds_section(
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    found: &Entity<FoundState>,
    cx: &App,
) -> AnyElement {
    let (add, id) = (connections.clone(), connection.id.clone());
    let section = form_section(
        "feeds-section",
        FEEDS.title(),
        column()
            .gap(Space::Md)
            .child(feed_rows(connections, connection, cx))
            .child(
                div().flex().child(
                    Button::new("add-feed", text("settings.feed.add"))
                        .leading_icon(IconName::Plus)
                        .on_click(move |_, window, cx| add_feed(&add, &id, window, cx)),
                ),
            ),
    );
    FEEDS.part(found, section).into_any_element()
}

/// The views `connection` gives, when it gives some.
fn views_section(
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    found: &Entity<FoundState>,
    cx: &App,
) -> Option<AnyElement> {
    let rows = default_view_rows(connections, connection, cx)?;
    let section = form_section(
        "views-section",
        VIEWS.title(),
        column()
            .gap(Space::Md)
            .child(Label::secondary(text("settings.default_views.description")))
            .child(rows),
    );
    Some(VIEWS.part(found, section).into_any_element())
}

/// A connection's account: who it signs in as and how, whether it can act; testing it, and
/// its menu.
fn account_row(connections: &Entity<ConnectionsStore>, connection: &ConnectionConfig, cx: &App) -> Item {
    let store = connections.read(cx);
    let id = connection.id.as_str();
    let host = host(&connection.url);
    let public = connection.auth == Auth::None;
    let check = store.check_of(id);
    let source = store.kind_of(connection).map(|kind| kind.identity());
    let how = if public {
        text("settings.account.none")
    } else {
        match store.token_of(id) {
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
    let row = match (store.problem(id, cx), check) {
        (Some(problem), _) => row.description_element(problem_line("account-problem".into(), problem, cx)),
        (None, Some(AccountCheck::Failed(error))) => {
            row.description_element(problem_line("account-problem".into(), error.clone(), cx))
        }
        (None, Some(AccountCheck::Checking)) => row.description(text("settings.check.checking")),
        (None, Some(AccountCheck::Signed { check, .. })) if !check.unreadable.is_empty() => row.description_element(
            problem_line("account-problem".into(), check.unreadable.join(" · ").into(), cx),
        ),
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
        let (entity, key) = (connections.clone(), id.to_owned());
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
        connection_menu(connections, connection, false),
    ))
}

/// A connection's write token, when its kind acts and it signs in with a token: none (it acts
/// with its read token) or kept, and what its last test said; adding, replacing or removing
/// it. The token itself is never shown.
fn write_token_row(
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    found: &Entity<FoundState>,
    cx: &App,
) -> Option<Item> {
    let store = connections.read(cx);
    let id = connection.id.as_str();
    if !takes_write_token(store, connection) {
        return None;
    }
    let stored = store.has_write_token(id);
    let row = WRITE_TOKEN.row(found).media(IconName::Pencil);
    let check = store.check_of(id);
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
    let (entity, key) = (connections.clone(), id.to_owned());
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
    let (entity, key) = (connections.clone(), id.to_owned());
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
    connections: &Entity<ConnectionsStore>,
    connection: &ConnectionConfig,
    cx: &App,
) -> Option<AnyElement> {
    let store = connections.read(cx);
    let views = default_views(store, connection)?;
    let rows = views.iter().fold(
        ItemGroup::new("default-views", text("settings.default_views")),
        |group, view| {
            let shown = !connection.hidden_views.iter().any(|hidden| hidden == view.id);
            let (connections, id, name) = (connections.clone(), connection.id.clone(), view.id);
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
fn feed_rows(connections: &Entity<ConnectionsStore>, connection: &ConnectionConfig, cx: &App) -> AnyElement {
    let store = connections.read(cx);
    let id = connection.id.as_str();
    let kinds = store.kind_of(connection).map_or(&[][..], |kind| kind.feed_kinds());
    let errors = store.feed_errors(cx);
    let feeds: Vec<&FeedConfig> = store.feeds_of(id).collect();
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
                    Some(error) => {
                        row.description_element(problem_line(eid("feed-problem", &feed.id), error.clone().into(), cx))
                    }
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
                    let (connections, feed) = (connections.clone(), feed.id.clone());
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
