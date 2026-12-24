//! The command palette (#686): the field in the middle of the title bar that runs the app's
//! commands and finds items, its results hanging under it ([`CommandPalette`]).
//!
//! - Nothing typed, it lists the items opened lately (the latest first, kept across restarts:
//!   [`Engine::item_opened`]), then the commands: what the open item can do now, then the app's,
//!   each with the keys bound to it (the shell's commands, the list the centre's shortcuts come
//!   from).
//! - Typing, the commands whose words match, then the stored items the engine finds
//!   ([`Engine::palette_search`]: a reference first, then by text, a match in a description or a
//!   comment apart), and a row per connection to search its forge for the text.
//! - Local first, the forges on demand: nothing goes over the network while typing. A forge is
//!   searched ([`Engine::forge_search`]) when its row is chosen, and a pasted link to an item not
//!   stored is read ([`Engine::read_item`]) when it is opened.
//!
//! Chosen, an item opens in a tab, the palette closing and the keys going to its composer; a
//! command runs, the focus back where it was first; a forge's search shows its answer in place,
//! the focus staying in the field.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Engine, PaletteItem, PaletteMatch, PaletteResults, SearchField};
use gargouille_model::{Item, ItemKey, ItemLink, ItemState, SourceIdentity, Timestamp};
use gargouille_ui::tokens::Width;
use gargouille_ui::{
    CommandPalette, Empty, FocusCommandPalette, IconName, ItemMark, SearchListEvent, SearchListLabels, SearchListRow,
    SearchListSection, SearchListState, SourceMark,
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Task, WeakEntity, Window};

use super::commands::{Command, Run, keys_of};
use super::{Destination, Shell};
use crate::text;

/// How many outlines of results a forge's section shows while it searches.
const WAITING_ROWS: usize = 3;

/// The command palette: what is typed, what the engine found for it, the forges searched for it
/// and the link being read.
pub struct Palette {
    shell: WeakEntity<Shell>,
    engine: Arc<Engine>,
    state: Entity<SearchListState>,
    /// What is typed, trimmed.
    query: String,
    /// What the engine found for `query`, once it answered.
    found: Option<PaletteResults>,
    /// The engine's search for `query`; replaced (so its answer dropped) at each change.
    searching: Option<Task<()>>,
    /// Why the engine could not search for `query`.
    failed: Option<SharedString>,
    /// A result chosen while the engine searched for `query`: its place, chosen once it answers,
    /// among what it found.
    pending: Option<usize>,
    /// The forges searched for `query`, in the order chosen.
    forges: Vec<Forge>,
    /// The pasted link being read, or why it could not be.
    link: Option<LinkRead>,
    /// Whether its results were open, last it looked: as they open with nothing typed, the items
    /// opened lately are read again.
    open: bool,
    _events: [Subscription; 2],
}

impl std::fmt::Debug for Palette {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Palette")
            .field("forges", &self.forges.len())
            .finish_non_exhaustive()
    }
}

/// A forge searched for what is typed: through `connection`.
struct Forge {
    connection: String,
    asked: Asked,
}

/// Where a forge's search is.
enum Asked {
    /// Asked; dropping the task drops its answer.
    Searching(#[expect(dead_code, reason = "held: dropped, its answer is")] Task<()>),
    Found(Vec<Item>),
    Failed(SharedString),
}

/// A pasted link to an item not stored, opened: being read, or why it could not be.
enum LinkRead {
    Reading(#[expect(dead_code, reason = "held: dropped, its answer is")] Task<()>),
    Failed(SharedString),
}

/// What a result does when chosen, in the order the results are drawn.
enum Target {
    Command(Run),
    Open(Destination),
    /// Reads the linked item, not stored, then opens it.
    ReadLink(ItemLink),
    /// Searches the forge of a connection.
    Search(String),
}

/// The results as drawn: their sections, what each result does, in order, and their count in
/// words.
struct Results {
    sections: Vec<SearchListSection>,
    targets: Vec<Target>,
    status: SharedString,
    /// Nothing matches what is typed: no command, no item.
    nothing: bool,
}

impl Palette {
    /// The palette of the frame `shell`, finding items with `engine`, searching the forges of
    /// its connections.
    pub fn new(shell: WeakEntity<Shell>, engine: Arc<Engine>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| SearchListState::new(text("palette.placeholder"), window, cx));
        let events = cx.subscribe_in(&state, window, |palette, _, event: &SearchListEvent, window, cx| {
            match event {
                SearchListEvent::Query(query) => palette.find(query.trim(), window, cx),
                SearchListEvent::Confirm(at) => palette.choose(*at, window, cx),
                // The focus is already back where it was.
                SearchListEvent::Dismiss => {}
            }
        });
        let opened = cx.observe_in(&state, window, |palette, state, window, cx| {
            let open = state.read(cx).is_open();
            if open && !palette.open && palette.query.is_empty() {
                palette.ask(String::new(), window, cx);
            }
            palette.open = open;
        });
        Self {
            shell,
            engine,
            state,
            query: String::new(),
            found: None,
            searching: None,
            failed: None,
            pending: None,
            forges: Vec::new(),
            link: None,
            open: false,
            _events: [events, opened],
        }
    }

    /// Puts the focus in its field, its results open.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    /// `query` is typed: the stored items are searched for it, what was searched or read for the
    /// last text forgotten.
    fn find(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        if query == self.query {
            return;
        }
        query.clone_into(&mut self.query);
        self.forges.clear();
        self.link = None;
        self.failed = None;
        self.pending = None;
        if query.is_empty() {
            // Emptied: what was found for the text goes (a link's section with it), and the items
            // opened lately are read again.
            self.found = None;
        }
        self.ask(query.to_owned(), window, cx);
    }

    /// Asks the engine what it finds for `asked` (the items opened lately, nothing typed): what
    /// it found for the text before stays shown until it answers.
    fn ask(&mut self, asked: String, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.engine.palette_search(asked.clone());
        self.searching = Some(cx.spawn_in(window, async move |palette, cx| {
            let found = search.await;
            let _ = palette.update_in(cx, |palette, window, cx| {
                if palette.query != asked {
                    return;
                }
                palette.searching = None;
                match found {
                    Ok(found) => palette.found = Some(found),
                    Err(error) => {
                        tracing::warn!("the palette's search failed: {error}");
                        palette.found = None;
                        palette.failed = Some(
                            rust_i18n::t!("palette.status.search_failed", error = error.to_string())
                                .into_owned()
                                .into(),
                        );
                    }
                }
                if let Some(at) = palette.pending.take() {
                    palette.choose(at, window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The `at`-th result is chosen: an item opens, a command runs, a forge is searched.
    fn choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        // What shows is what the last text found: chosen once the engine answers for this one.
        // Nothing typed, what shows is what is chosen: the items opened lately only add to it.
        if self.searching.is_some() && !self.query.is_empty() {
            self.pending = Some(at);
            return;
        }
        let Some(target) = self.results(window, cx).targets.into_iter().nth(at) else {
            return;
        };
        match target {
            Target::Command(run) => {
                self.close(window, cx);
                match run {
                    Run::Action(action) => window.dispatch_action(action, cx),
                    Run::Item(id) => {
                        let _ = self
                            .shell
                            .update(cx, |shell, cx| shell.run_item_command(&id, window, cx));
                    }
                }
            }
            Target::Open(to) => self.open(to, window, cx),
            // Being read: once is enough.
            Target::ReadLink(_) if matches!(self.link, Some(LinkRead::Reading(_))) => {}
            Target::ReadLink(link) => self.read_link(&link, window, cx),
            Target::Search(connection) => self.search(connection, cx),
        }
    }

    /// Closes the results, the field emptied, the focus back where it was.
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.dismiss(window, cx));
    }

    /// Opens `to` in a tab, the palette closed: the keys go to what opened, straight from
    /// the field (back where they were when nothing can take them).
    fn open(&self, to: Destination, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self
            .shell
            .update(cx, |shell, cx| shell.open_item_for_keys(to, window, cx))
            .ok()
            .flatten();
        match opened {
            Some(composer) => self
                .state
                .update(cx, |state, cx| state.dismiss_to(&composer, window, cx)),
            None => self.close(window, cx),
        }
    }

    /// Reads the item of `link` from its source, then opens it at what the link points at; says why
    /// when it cannot.
    fn read_link(&mut self, link: &ItemLink, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.engine.read_item(link.key.clone());
        let source = self.source_name(&link.key);
        let (asked, link) = (self.query.clone(), link.clone());
        self.link = Some(LinkRead::Reading(cx.spawn_in(window, async move |palette, cx| {
            let read = read.await;
            let _ = palette.update_in(cx, |palette, window, cx| {
                if palette.query != asked {
                    return;
                }
                match read {
                    // Opened while the palette still has the keys: the user who moved on (a
                    // click, Tab, a shortcut) keeps the tab and the field they went to.
                    Ok(Some(item)) => {
                        palette.link = None;
                        if palette.state.read(cx).focus_handle(cx).contains_focused(window, cx) {
                            let to = Destination {
                                item: item.key,
                                link: Some(link),
                            };
                            palette.open(to, window, cx);
                        }
                    }
                    Ok(None) => {
                        let why = rust_i18n::t!("palette.link.not_found", source = source);
                        palette.link = Some(LinkRead::Failed(why.into_owned().into()));
                    }
                    Err(error) => {
                        let why = rust_i18n::t!("palette.link.failed", source = source, error = error.to_string());
                        palette.link = Some(LinkRead::Failed(why.into_owned().into()));
                    }
                }
                cx.notify();
            });
        })));
        cx.notify();
    }

    /// Searches `connection`'s forge for what is typed: its section waits in place, then shows
    /// what it found, or why it could not.
    fn search(&mut self, connection: String, cx: &mut Context<Self>) {
        let (asked, at) = (self.query.clone(), connection.clone());
        let search = self.engine.forge_search(connection.clone(), asked.clone());
        let task = cx.spawn(async move |palette, cx| {
            let found = search.await;
            let _ = palette.update(cx, |palette, cx| {
                if palette.query != asked {
                    return;
                }
                let name = palette.connection_name(&at);
                let Some(forge) = palette.forges.iter_mut().find(|forge| forge.connection == at) else {
                    return;
                };
                forge.asked = match found {
                    Ok(items) => Asked::Found(items),
                    Err(error) => Asked::Failed(
                        rust_i18n::t!("palette.forge.failed", source = name, error = error.to_string())
                            .into_owned()
                            .into(),
                    ),
                };
                cx.notify();
            });
        });
        match self.forges.iter_mut().find(|forge| forge.connection == connection) {
            Some(forge) => forge.asked = Asked::Searching(task),
            None => self.forges.push(Forge {
                connection,
                asked: Asked::Searching(task),
            }),
        }
        cx.notify();
    }

    /// The source of `key`, as it shows.
    fn source(&self, key: &ItemKey) -> Option<SourceIdentity> {
        self.engine.identity(key.kind())
    }

    /// The name of `key`'s source: "GitHub".
    fn source_name(&self, key: &ItemKey) -> SharedString {
        self.source(key).map_or_else(
            || SharedString::from(key.kind().to_owned()),
            |source| source.name.into(),
        )
    }

    /// The connections, each its id, its source and its host, in `sources.toml`'s order.
    fn connections(&self) -> Vec<(String, SourceIdentity, String)> {
        self.engine
            .connections()
            .iter()
            .filter_map(|connection| {
                let source = self.engine.identity(&connection.kind)?;
                let host = connection
                    .url
                    .split_once("://")
                    .map_or(connection.url.as_str(), |(_, rest)| rest)
                    .trim_end_matches('/')
                    .to_owned();
                Some((connection.id.clone(), source, host))
            })
            .collect()
    }

    /// How connection `id` is named where its search shows: its source's name, its host after it
    /// when another connection is of the same source.
    fn connection_name(&self, id: &str) -> SharedString {
        let connections = self.connections();
        connections.iter().find(|(known, ..)| known == id).map_or_else(
            || SharedString::from(id.to_owned()),
            |(_, source, host)| name_of(source, host, &connections),
        )
    }

    /// The results for what is typed, as drawn: in sections, each result with what it does.
    fn results(&self, window: &Window, cx: &mut Context<Self>) -> Results {
        let words: Vec<String> = self.query.split_whitespace().map(str::to_ascii_lowercase).collect();
        let commands = self
            .shell
            .upgrade()
            .map_or_default(|shell| shell.read(cx).commands(window, cx));
        let mut results = Results {
            sections: Vec::new(),
            targets: Vec::new(),
            status: SharedString::default(),
            nothing: false,
        };
        let now = Timestamp::now();
        // The engine's answer for what is typed now, or for the text before while it searches.
        let found = self.found.as_ref();
        let current = found.filter(|_| self.searching.is_none());
        let link = current.is_some_and(|found| found.link.is_some());
        if let Some(found) = found {
            if words.is_empty() {
                self.recent_section(found, now, &mut results);
            }
            self.link_section(found, now, &mut results, cx);
        }
        let matched: Vec<(Command, Vec<Range<usize>>)> = commands
            .into_iter()
            .filter_map(|command| {
                let marks = marks(&command.title, &words)?;
                Some((command, marks))
            })
            .collect();
        let commands_found = matched.len();
        if !matched.is_empty() {
            let mut section = SearchListSection::new("palette-commands").title(text("palette.commands"));
            if !words.is_empty() {
                section = section.count(matched.len().to_string());
            }
            for (command, marks) in matched {
                let mut row = SearchListRow::new(command.title.clone())
                    .icon(command.icon)
                    .title_matches(marks)
                    .detail(command.detail.clone())
                    .label(command.label.clone());
                if let Some(keys) = command.keys.clone() {
                    row = row.shortcut(keys);
                }
                section = section.row(row);
                results.targets.push(Target::Command(command.run));
            }
            results.sections.push(section);
        }
        let mut items_found = 0;
        if let Some(found) = found {
            items_found = self.item_sections(found, now, &mut results);
        }
        let mut searches = 0;
        if !words.is_empty() && !link {
            searches = self.forge_sections(&mut results, now, cx);
        }
        let shown = results.targets.len();
        let local = commands_found + items_found + usize::from(self.link.is_some());
        results.nothing = !words.is_empty() && current.is_some() && local == 0 && !link;
        let mut status = if results.nothing {
            plural("palette.status.nothing", searches)
        } else {
            plural("palette.status.results", shown)
        };
        for forge in &self.forges {
            let name = self.connection_name(&forge.connection);
            match forge.asked {
                Asked::Searching(_) => status.push_str(&rust_i18n::t!("palette.status.searching", source = name)),
                Asked::Failed(_) => status.push_str(&rust_i18n::t!("palette.status.failed", source = name)),
                Asked::Found(_) => {}
            }
        }
        if let Some(failed) = &self.failed {
            status = failed.to_string();
        }
        if matches!(self.link, Some(LinkRead::Reading(_))) {
            status = text("palette.status.reading").to_string();
        }
        results.status = status.into();
        results
    }

    /// Nothing typed: the items opened lately, the latest first, as their own section.
    fn recent_section(&self, found: &PaletteResults, now: Timestamp, results: &mut Results) {
        let recent: Vec<&PaletteItem> = found
            .items
            .iter()
            .filter(|item| item.found == PaletteMatch::Recent)
            .collect();
        if recent.is_empty() {
            return;
        }
        let section = recent.iter().fold(
            SearchListSection::new("palette-recent").title(text("palette.recent")),
            |section, found| section.row(self.item_row(&found.item, now)),
        );
        results.sections.push(section);
        results
            .targets
            .extend(recent.iter().map(|found| Target::Open(found.item.key.clone().into())));
    }

    /// The pasted link's section, when the engine found one: its item when it is stored; else
    /// the offer to read it, being read, or why it could not be.
    fn link_section(&self, found: &PaletteResults, now: Timestamp, results: &mut Results, cx: &mut Context<Self>) {
        let Some(link) = found.link.clone() else { return };
        let section = SearchListSection::new("palette-link").title(text("palette.link"));
        if let Some(item) = found.items.iter().find(|item| item.found == PaletteMatch::Link) {
            results.sections.push(section.row(self.item_row(&item.item, now)));
            results.targets.push(Target::Open(link.into()));
            return;
        }
        let source = self.source_name(&link.key);
        match &self.link {
            Some(LinkRead::Failed(why)) => {
                let palette = cx.weak_entity();
                results
                    .sections
                    .push(section.problem(why.clone(), text("palette.retry"), move |window, cx| {
                        let _ = palette.update(cx, |palette, cx| palette.read_link(&link, window, cx));
                    }));
            }
            reading => {
                let reference = self.engine.reference(&link.key);
                let detail = rust_i18n::t!("palette.link.detail", host = link.key.host(), source = source.clone());
                let mut row =
                    SearchListRow::new(rust_i18n::t!("palette.link.open", reference = reference).into_owned())
                        .icon(IconName::Link)
                        .detail(detail.into_owned());
                if reading.is_some() {
                    row = row.waiting(rust_i18n::t!("palette.link.reading", source = source).into_owned());
                }
                results.sections.push(section.row(row));
                results.targets.push(Target::ReadLink(link));
            }
        }
    }

    /// The stored items found: by what they say of themselves, then by their description or a
    /// comment; how many.
    fn item_sections(&self, found: &PaletteResults, now: Timestamp, results: &mut Results) -> usize {
        let (deep, own): (Vec<&PaletteItem>, Vec<&PaletteItem>) = found
            .items
            .iter()
            .filter(|item| !matches!(item.found, PaletteMatch::Link | PaletteMatch::Recent))
            .partition(|item| {
                matches!(&item.found, PaletteMatch::Text { field, .. }
                    if matches!(field, SearchField::Description | SearchField::Comments))
            });
        if !own.is_empty() {
            let section = own.iter().fold(
                SearchListSection::new("palette-items")
                    .title(text("palette.items"))
                    .count(own.len().to_string()),
                |section, found| {
                    let mut row = self.item_row(&found.item, now);
                    if let PaletteMatch::Text {
                        field: SearchField::Title,
                        snippet,
                    } = &found.found
                        && snippet.text == found.item.title
                    {
                        row = row.title_matches(snippet.marks.clone());
                    }
                    section.row(row)
                },
            );
            results.sections.push(section);
            results
                .targets
                .extend(own.iter().map(|found| Target::Open(found.item.key.clone().into())));
        }
        if !deep.is_empty() {
            let section = deep.iter().fold(
                SearchListSection::new("palette-text")
                    .title(text("palette.deep"))
                    .count(deep.len().to_string()),
                |section, found| section.row(self.deep_row(found)),
            );
            results.sections.push(section);
            results
                .targets
                .extend(deep.iter().map(|found| Target::Open(found.item.key.clone().into())));
        }
        own.len() + deep.len()
    }

    /// The forges searched for what is typed, each its section, then the offer to search the
    /// others; how many offers.
    fn forge_sections(&self, results: &mut Results, now: Timestamp, cx: &mut Context<Self>) -> usize {
        let words: Vec<String> = self.query.split_whitespace().map(str::to_ascii_lowercase).collect();
        let connections = self.connections();
        for forge in &self.forges {
            let Some((id, source, host)) = connections.iter().find(|(id, ..)| *id == forge.connection) else {
                continue;
            };
            let name = name_of(source, host, &connections);
            let section = SearchListSection::new(SharedString::from(format!("palette-forge-{id}"))).title(name.clone());
            match &forge.asked {
                Asked::Searching(_) => {
                    let waiting = rust_i18n::t!("palette.forge.searching", source = name);
                    results
                        .sections
                        .push(section.waiting(waiting.into_owned(), WAITING_ROWS));
                }
                Asked::Found(items) => {
                    // What is listed above it already (stored, found here too) is not again.
                    let above = |item: &&Item| {
                        self.found
                            .as_ref()
                            .is_some_and(|found| found.items.iter().any(|listed| listed.item.key == item.key))
                    };
                    let new: Vec<&Item> = items.iter().filter(|item| !above(item)).collect();
                    let count = match items.len() - new.len() {
                        0 => new.len().to_string(),
                        listed => rust_i18n::t!("palette.forge.count", count = new.len(), above = listed).into_owned(),
                    };
                    let section = new.iter().fold(section.count(count), |section, item| {
                        // The forge's own matching is not said: the words typed, where they are.
                        let marks = marks(&item.title, &words).unwrap_or_default();
                        section.row(self.item_row(item, now).title_matches(marks))
                    });
                    results.sections.push(section);
                    results
                        .targets
                        .extend(new.iter().map(|item| Target::Open(item.key.clone().into())));
                }
                Asked::Failed(why) => {
                    let (palette, connection) = (cx.weak_entity(), forge.connection.clone());
                    results
                        .sections
                        .push(section.problem(why.clone(), text("palette.retry"), move |_, cx| {
                            let _ = palette.update(cx, |palette, cx| palette.search(connection.clone(), cx));
                        }));
                }
            }
        }
        let offers: Vec<_> = connections
            .iter()
            .filter(|(id, ..)| !self.forges.iter().any(|forge| forge.connection == *id))
            .collect();
        if offers.is_empty() {
            return 0;
        }
        let section = offers.iter().fold(
            SearchListSection::new("palette-forges").title(text("palette.forges")),
            |section, (id, source, host)| {
                let name = name_of(source, host, &connections);
                let (source, mark) = (*source, SharedString::from(format!("palette-forge-mark-{id}")));
                section.row(
                    SearchListRow::new(
                        rust_i18n::t!(
                            "palette.forge.search",
                            source = name.clone(),
                            text = self.query.as_str()
                        )
                        .into_owned(),
                    )
                    .detail(rust_i18n::t!("palette.forge.detail", source = name).into_owned())
                    .media(move |_, _| SourceMark::new(mark.clone(), source)),
                )
            },
        );
        results.sections.push(section);
        results
            .targets
            .extend(offers.iter().map(|(id, ..)| Target::Search(id.clone())));
        offers.len()
    }

    /// An item as a result: its mark, its title, then where it is, its state, who and when.
    fn item_row(&self, item: &Item, now: Timestamp) -> SearchListRow {
        let reference = self.engine.reference(&item.key);
        let mut facts = vec![SharedString::from(reference.clone())];
        if item.state != ItemState::Open {
            facts.push(text(&format!("state.{}", item.state.as_str())));
        }
        facts.extend(item.author.clone().map(SharedString::from));
        facts.push(crate::common::words::short_time(item.updated_at, now));
        let detail = facts.iter().map(SharedString::as_ref).collect::<Vec<_>>().join(" · ");
        let row = SearchListRow::new(item.title.clone())
            .detail(detail)
            .label(format!("{reference}, {}", item.title));
        self.with_mark(row, item)
    }

    /// An item found by its description or a comment: its title, then the text it was found in,
    /// what matched in bold.
    fn deep_row(&self, found: &PaletteItem) -> SearchListRow {
        let item = &found.item;
        let PaletteMatch::Text { field, snippet } = &found.found else {
            return self.item_row(item, Timestamp::now());
        };
        let (place, icon) = if *field == SearchField::Description {
            (text("palette.deep.description"), IconName::FileText)
        } else {
            (text("palette.deep.comment"), IconName::MessageSquare)
        };
        let prefix = format!("{place}: ");
        let marks = snippet
            .marks
            .iter()
            .map(|mark| mark.start + prefix.len()..mark.end + prefix.len());
        let reference = self.engine.reference(&item.key);
        let row = SearchListRow::new(item.title.clone())
            .detail(format!("{prefix}{}", snippet.text))
            .detail_matches(marks)
            .detail_icon(icon)
            .label(format!("{reference}, {}, {place}", item.title));
        self.with_mark(row, item)
    }

    /// `row` with `item`'s mark before it, when its source is known.
    fn with_mark(&self, row: SearchListRow, item: &Item) -> SearchListRow {
        match self.source(&item.key) {
            Some(source) => {
                let (kind, state) = (item.item_type, item.state);
                row.media(move |_, _| ItemMark::new(kind, state, source))
            }
            None => row,
        }
    }
}

/// How a connection of `source` at `host` is named, among `connections`: the source's name, the
/// host after it when another is of the same source.
fn name_of(source: &SourceIdentity, host: &str, connections: &[(String, SourceIdentity, String)]) -> SharedString {
    let same = connections.iter().filter(|(_, other, _)| other.id == source.id).count();
    if same > 1 {
        format!("{} ({host})", source.name).into()
    } else {
        source.name.into()
    }
}

/// Where each of `words` is in `text`, whatever the case: none unless each is somewhere. No
/// words match everything, with nothing marked.
fn marks(text: &str, words: &[String]) -> Option<Vec<Range<usize>>> {
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    for word in words {
        let at = lower.find(word.as_str())?;
        found.push(at..at + word.len());
    }
    found.sort_by_key(|range| range.start);
    Some(found)
}

/// `count` in the words of `key`'s `.one` or `.other`.
fn plural(key: &str, count: usize) -> String {
    let form = if count == 1 { "one" } else { "other" };
    rust_i18n::t!(&format!("{key}.{form}"), count = count).into_owned()
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.results(window, cx);
        let labels = SearchListLabels {
            field: text("palette.label"),
            results: text("palette.results"),
            position: Rc::new(|at, count| {
                rust_i18n::t!("palette.position", at = at, count = count)
                    .into_owned()
                    .into()
            }),
        };
        let query = self.query.clone();
        let palette = results
            .sections
            .into_iter()
            .fold(
                CommandPalette::new("palette", &self.state, labels),
                CommandPalette::section,
            )
            .status(results.status)
            .when_some(keys_of(window, &FocusCommandPalette), CommandPalette::shortcut)
            .when(results.nothing, |palette| {
                palette.empty(move |_, _| {
                    Empty::new(
                        "palette-nothing",
                        IconName::Search,
                        rust_i18n::t!("palette.nothing.title", text = query.as_str()).into_owned(),
                    )
                    .description(text("palette.nothing.description"))
                })
            });
        palette.w(Width::Reading.rems()).max_w_full()
    }
}
