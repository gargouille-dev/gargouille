//! Adding a feed to a connection, in a dialog: where it goes (the notifications, for the inbox,
//! or a list for views, #418), what to read, its name, and the kind's own settings.

use std::sync::Arc;

use gargouille_engine::NewFeed;
use gargouille_source::{ConnectionConfig, FeedKind, SourceKind};
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Dialog, Field, IndexPath, Input, InputState, SearchableListItem, SearchableVec, Select, SelectEvent, SelectState,
    Tag, TagVariant, Toggle, ToggleGroup, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, ElementId, Entity, SharedString, Subscription, WeakEntity, Window, div};

use crate::common::words::id_from;
use crate::pages::settings::components::{column, field_row, host};
use crate::state::{AccountCheck, ConnectionsStore};
use crate::{Setup, text};

/// A choice whose label is not its value: a feed kind's label and id.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    value: SharedString,
    title: SharedString,
    /// Marked experimental: it rests on what its source does not promise to keep.
    experimental: bool,
}

impl SearchableListItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(Space::Sm)
            .child(self.title.clone())
            .children(self.experimental.then(|| {
                Tag::new(
                    format!("feed-kind-experimental-{}", self.value),
                    text("settings.feed.experimental"),
                )
                .variant(TagVariant::Warning)
                .size(ControlSize::Sm)
            }))
    }
}

/// A setting's label, or its name when there is no translation for it.
fn option_label(option: &str) -> SharedString {
    let key = format!("settings.option.{option}");
    let label = rust_i18n::t!(&key).into_owned();
    if label == key {
        option.to_owned().into()
    } else {
        label.into()
    }
}

/// A setting's `part` (`description`, said under it; `placeholder`, in it while empty), when
/// it has one.
fn option_text(option: &str, part: &str) -> Option<SharedString> {
    let key = format!("settings.option.{option}.{part}");
    let said = rust_i18n::t!(&key).into_owned();
    (said != key).then(|| said.into())
}

/// The settings shown side by side: a project's owner and number.
const SIDE_BY_SIDE: [&str; 2] = ["owner", "number"];

/// The "add a feed" dialog's state, for one connection.
struct FeedForm {
    connections: WeakEntity<ConnectionsStore>,
    setup: Arc<Setup>,
    connection: ConnectionConfig,
    /// Where the feed goes: the inbox (an event feed) or views (a list feed).
    events: bool,
    kind: Entity<SelectState<SearchableVec<Choice>>>,
    name: Entity<InputState>,
    /// The kind's settings, in the order it declares them.
    options: Vec<(&'static str, Entity<InputState>)>,
    name_error: Option<SharedString>,
    /// What went wrong writing the feed.
    error: Option<SharedString>,
    _subscription: Option<Subscription>,
}

impl FeedForm {
    fn source_kind(&self) -> Option<&Arc<dyn SourceKind>> {
        self.setup.kind(&self.connection.kind)
    }

    /// The connection's kinds of feed that go where `events` says.
    fn kinds(&self, events: bool) -> Vec<&'static FeedKind> {
        offered(self.source_kind(), &self.connection)
            .into_iter()
            .filter(|kind| kind.event == events)
            .collect()
    }

    /// The feed goes to the inbox (`events`) or to views: what to read is chosen among those.
    fn set_events(&mut self, events: bool, window: &mut Window, cx: &mut Context<Self>) {
        if events == self.events {
            return;
        }
        self.events = events;
        let choices = choices(&self.kinds(events));
        self.kind.update(cx, |kind, cx| {
            kind.set_items(SearchableVec::new(choices), window, cx);
            kind.set_selected_index(Some(IndexPath::new(0)), window, cx);
        });
        self.kind_changed(window, cx);
    }

    fn selected_kind(&self, cx: &App) -> Option<SharedString> {
        self.kind.read(cx).selected_value().cloned()
    }

    /// Why the chosen feed kind is experimental, when it is.
    fn experimental(&self, cx: &App) -> Option<&'static str> {
        let feed = self.selected_kind(cx)?;
        self.source_kind()?
            .feed_kinds()
            .iter()
            .find(|kind| kind.id == feed.as_ref())?
            .experimental
    }

    /// One field per setting of the chosen feed kind.
    fn kind_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let feed = self.selected_kind(cx).unwrap_or_default();
        let names = self.source_kind().map_or(&[][..], |kind| kind.feed_options(&feed));
        self.options = names
            .iter()
            .map(|&name| {
                let placeholder = option_text(name, "placeholder");
                let input = cx.new(|cx| {
                    let input = InputState::new(window, cx);
                    match placeholder {
                        Some(placeholder) => input.placeholder(placeholder),
                        None => input,
                    }
                });
                (name, input)
            })
            .collect();
        self.error = None;
        cx.notify();
    }

    /// Writes the feed to `sources.toml`; true once it is there.
    fn add(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(kind) = self.selected_kind(cx) else {
            return false;
        };
        let name = self.name.read(cx).value().trim().to_owned();
        self.error = None;
        self.name_error = name.is_empty().then(|| text("settings.error.feed_name"));
        cx.notify();
        if self.name_error.is_some() {
            return false;
        }
        let options: Vec<(String, String)> = self
            .options
            .iter()
            .map(|(option, input)| ((*option).to_owned(), input.read(cx).value().trim().to_owned()))
            .filter(|(_, value)| !value.is_empty())
            .collect();
        let added = self.connections.update(cx, |connections, cx| {
            connections.change(
                |file| {
                    let taken: Vec<String> = file.config()?.feeds.into_iter().map(|feed| feed.id).collect();
                    file.add_feed(&NewFeed {
                        id: id_from(&name, "feed", &taken),
                        connection: self.connection.id.clone(),
                        kind: kind.to_string(),
                        name: Some(name),
                        options,
                    })
                },
                cx,
            )
        });
        match added {
            // Gone: Gargouille is closing.
            Ok(Ok(())) | Err(_) => true,
            Ok(Err(error)) => {
                self.error = Some(error);
                false
            }
        }
    }
}

/// Opens the "add a feed" dialog for connection `id`; once added, the feed is in `sources.toml`
/// and the engine starts again on it.
pub(super) fn add_feed(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
    let (setup, connection, login) = {
        let connections = connections.read(cx);
        let login = match connections.check_of(id) {
            Some(AccountCheck::Signed { check, .. }) => Some(SharedString::from(check.read.login.clone())),
            _ => None,
        };
        (Arc::clone(connections.setup()), connections.get(id).cloned(), login)
    };
    let Some(connection) = connection else { return };
    let all = offered(setup.kind(&connection.kind), &connection);
    // The notifications first, when the kind has some documented ones (an experimental kind is
    // never what the dialog opens on).
    let events = all.iter().any(|kind| kind.event && kind.experimental.is_none()) || all.iter().all(|kind| kind.event);
    let kinds: Vec<&FeedKind> = all.into_iter().filter(|kind| kind.event == events).collect();
    let kind = cx.new(|cx| SelectState::new(SearchableVec::new(choices(&kinds)), Some(IndexPath::new(0)), window, cx));
    let name = cx.new(|cx| InputState::new(window, cx));
    let host = host(&connection.url);
    let form = cx.new(|cx| {
        let subscription = cx.subscribe_in(
            &kind,
            window,
            |form: &mut FeedForm, _, event: &SelectEvent<SearchableVec<Choice>>, window, cx| {
                if matches!(event, SelectEvent::Confirm(Some(_))) {
                    form.kind_changed(window, cx);
                }
            },
        );
        let mut form = FeedForm {
            connections: connections.downgrade(),
            setup,
            connection,
            events,
            kind: kind.clone(),
            name,
            options: Vec::new(),
            name_error: None,
            error: None,
            _subscription: Some(subscription),
        };
        form.kind_changed(window, cx);
        form
    });
    let description: SharedString = if let Some(login) = login {
        rust_i18n::t!("settings.feed.add.from_as", host = host, login = login)
    } else {
        rust_i18n::t!("settings.feed.add.from", host = host)
    }
    .into_owned()
    .into();
    open_dialog(window, cx, move |_, _| {
        let (body, add) = (form.clone(), form.clone());
        Dialog::new(text("settings.feed.add.title"))
            .description(description.clone())
            .body(move |_, cx| render_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(text("settings.feed.add.button"), true, move |_, window, cx| {
                let added = add.update(cx, |form, cx| form.add(cx));
                // Not added, the form says why.
                window.refresh();
                added
            })
    });
    // The first field has the focus.
    kind.update(cx, |kind, cx| kind.focus(window, cx));
}

/// The choices of what to read among `kinds`: each one's label, by its id.
fn choices(kinds: &[&FeedKind]) -> Vec<Choice> {
    kinds
        .iter()
        .map(|feed| Choice {
            value: feed.id.into(),
            title: feed.label.into(),
            experimental: feed.experimental.is_some(),
        })
        .collect()
}

/// The kinds of feed `connection` can read (Jira's notifications need Jira Cloud and an account).
fn offered(kind: Option<&Arc<dyn SourceKind>>, connection: &ConnectionConfig) -> Vec<&'static FeedKind> {
    kind.into_iter()
        .flat_map(|kind| {
            kind.feed_kinds()
                .iter()
                .filter(|feed| kind.offers_feed(feed.id, connection))
        })
        .collect()
}

/// Where the feed goes, side by side: the notifications (the inbox) or a list for views; one
/// the connection's kind has no feed of cannot be chosen.
fn goes_toggles(form: &Entity<FeedForm>, state: &FeedForm) -> ToggleGroup {
    [(true, "settings.feed.goes.events"), (false, "settings.feed.goes.list")]
        .into_iter()
        .enumerate()
        .fold(
            ToggleGroup::new("feed-goes", text("settings.feed.goes"))
                .single(true)
                .segmented(true)
                .outline(true)
                .on_click({
                    let form = form.clone();
                    move |pressed: &Vec<bool>, window, cx| {
                        if let Some(at) = pressed.iter().position(|pressed| *pressed) {
                            form.update(cx, |form, cx| form.set_events(at == 0, window, cx));
                        }
                        window.refresh();
                    }
                }),
            |group, (index, (events, label))| {
                group.child(
                    Toggle::new(("feed-goes", index), text(label))
                        .checked(state.events == events)
                        .disabled(state.kinds(events).is_empty()),
                )
            },
        )
}

/// The dialog's fields.
fn render_form(form: &Entity<FeedForm>, cx: &App) -> AnyElement {
    let state = form.read(cx);
    let option_field = |option: &str, input: &Entity<InputState>| {
        let label = option_label(option);
        let field = Field::new(
            ElementId::Name(format!("feed-option-{option}-field").into()),
            label.clone(),
        )
        .control(Input::new(
            ElementId::Name(format!("feed-option-{option}").into()),
            input,
            label,
        ));
        match option_text(option, "description") {
            Some(description) => field.description(description),
            None => field,
        }
        .into_any_element()
    };
    let side: Vec<AnyElement> = state
        .options
        .iter()
        .filter(|(option, _)| SIDE_BY_SIDE.contains(option))
        .map(|(option, input)| option_field(option, input))
        .collect();
    let side_by_side = side.len() == SIDE_BY_SIDE.len();
    let side = side_by_side.then(|| field_row(side));
    let rest: Vec<AnyElement> = state
        .options
        .iter()
        .filter(|(option, _)| !side_by_side || !SIDE_BY_SIDE.contains(option))
        .map(|(option, input)| option_field(option, input))
        .collect();
    let goes = text(if state.events {
        "settings.feed.goes.events.description"
    } else {
        "settings.feed.goes.list.description"
    });
    column()
        .gap(Space::Lg)
        .child(
            Field::new("feed-goes-field", text("settings.feed.goes"))
                .description(goes)
                .control(goes_toggles(form, state)),
        )
        .child({
            let field = Field::new("feed-kind-field", text("settings.feed.kind")).control(Select::new(
                "feed-kind",
                &state.kind,
                text("settings.feed.kind"),
            ));
            match state.experimental(cx) {
                Some(why) => field.description(why),
                None => field,
            }
        })
        .child(
            Field::new("feed-name-field", text("settings.feed.name"))
                .error(state.name_error.clone().or_else(|| state.error.clone()))
                .control(Input::new("feed-name", &state.name, text("settings.feed.name"))),
        )
        .children(side)
        .children(rest)
        .into_any_element()
}
