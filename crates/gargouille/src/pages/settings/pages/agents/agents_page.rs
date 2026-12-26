//! The Agents page: each agent, how it reaches its model, an old protocol or a problem; then where
//! new sessions' folders are made.

use std::path::PathBuf;
use std::rc::Rc;

use gargouille_model::agent::ModelAccess;
use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Button, ButtonVariant, Empty, FoundState, IconName, Item, ItemGroup, ItemSize, Label, Menu, MenuItem,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use super::dialogs::{add_agent, confirm_remove_agent};
use super::sessions_root::sessions_section;
use super::words::agent_about;
use crate::config::shared_settings::SharedSettings;
use crate::pages::settings::components::{column, eid, frame, note, page, problem_line, surface};
use crate::pages::settings::{OpenPage, SettingsPage};
use crate::parts::tell::told;
use crate::state::{AgentCheck, AgentsStore};
use crate::text;

/// The page of the coding agents: Gargouille's own and the user's.
pub(in crate::pages::settings) struct AgentsPage {
    agents: Entity<AgentsStore>,
    /// `settings.toml`: where new sessions' folders are made.
    settings: Entity<SharedSettings>,
    /// The data directory, where they are unless it says otherwise.
    data: PathBuf,
    /// Opens an agent's own page.
    open: OpenPage,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: [Subscription; 2],
}

impl AgentsPage {
    /// The page of `agents`, and of where `settings` have sessions made (in the data directory
    /// `data` unless they say elsewhere); a row opens its agent's page through `open`. Each agent
    /// is asked what it is, once per engine. The setting `found` says is marked.
    pub(in crate::pages::settings) fn new(
        agents: Entity<AgentsStore>,
        settings: Entity<SharedSettings>,
        data: PathBuf,
        open: OpenPage,
        found: Entity<FoundState>,
        cx: &mut Context<Self>,
    ) -> Self {
        agents.update(cx, |agents, cx| agents.check_once(None, cx));
        Self {
            _changes: [
                cx.observe(&agents, |_, agents, cx| {
                    // Another engine knows nothing of them yet.
                    agents.update(cx, |agents, cx| agents.check_once(None, cx));
                    cx.notify();
                }),
                cx.observe(&settings, |_, _, cx| cx.notify()),
            ],
            agents,
            settings,
            data,
            open,
            found,
        }
    }
}

impl Render for AgentsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.agents.read(cx);
        if let Some(error) = agents.unreadable() {
            return frame(
                Empty::new(
                    "agents-unreadable",
                    IconName::CircleAlert,
                    text("settings.agents.unreadable"),
                )
                .description(error.clone()),
            );
        }
        let rows = rows(agents);
        frame(page(
            "agents-page",
            text("settings.section.agents"),
            &self.found,
            [
                agents_section(rows, &self.agents, &self.open, cx),
                sessions_section(&self.settings, &self.data, &self.found, cx),
            ],
        ))
    }
}

// What the page shows.

/// An agent, as its row shows it.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: String,
    name: String,
    built_in: bool,
    is_default: bool,
    state: State,
}

/// What is known of an agent, as its row says it.
#[derive(Debug, PartialEq, Eq)]
enum State {
    /// Its program, `command`, is not found.
    NotFound { command: String },
    /// Not asked what it is yet.
    Unchecked,
    /// Being asked.
    Checking,
    /// What is wrong: it did not start, or its provider cannot be reached.
    Problem(SharedString),
    /// How it reaches its model, and an old protocol.
    Said(SharedString),
}

/// The rows of `agents`, in order.
fn rows(agents: &AgentsStore) -> Vec<Row> {
    let state = |id: &str, name: &str| match agents.check_of(id) {
        None => State::Unchecked,
        Some(AgentCheck::Checking) => State::Checking,
        Some(AgentCheck::Failed(error)) => State::Problem(error.clone()),
        Some(AgentCheck::Said(checked)) => match &checked.access {
            ModelAccess::Provider(through) if let Some(failure) = &through.failure => {
                State::Problem(failure.clone().into())
            }
            _ => State::Said(agent_about(checked, name).into()),
        },
    };
    agents
        .all()
        .iter()
        .map(|agent| Row {
            id: agent.id.clone(),
            name: agent.name.clone(),
            built_in: agent.built_in,
            is_default: agents.is_default(&agent.id),
            state: if agents.installed(&agent.id) {
                state(&agent.id, &agent.name)
            } else {
                State::NotFound {
                    command: agent.command.clone(),
                }
            },
        })
        .collect()
}

impl Row {
    /// The quiet fact at its end: "Default", "Not installed", both, or none.
    fn note(&self) -> Option<SharedString> {
        let notes: Vec<String> = [
            self.is_default.then(|| text("settings.agent.default")),
            matches!(self.state, State::NotFound { .. }).then(|| text("settings.agent.not_installed")),
        ]
        .into_iter()
        .flatten()
        .map(|line| line.to_string())
        .collect();
        (!notes.is_empty()).then(|| notes.join(" · ").into())
    }
}

// Drawing it.

/// The agents, then adding one.
fn agents_section(rows: Vec<Row>, agents: &Entity<AgentsStore>, open: &OpenPage, cx: &App) -> AnyElement {
    let group = rows.into_iter().fold(
        ItemGroup::new("agents", text("settings.section.agents")),
        |group, row| group.item(agent_row(row, agents, open, cx)),
    );
    let add = {
        let agents = agents.clone();
        Button::new("add-agent", text("settings.agent.add.open"))
            .leading_icon(IconName::Plus)
            .on_click(move |_, window, cx| add_agent(&agents, window, cx))
    };
    column()
        .gap(Space::Md)
        .child(surface("agents", text("settings.section.agents"), group, cx))
        .child(div().flex().child(add))
        .into_any_element()
}

/// One agent's row: its name, its state, whether it is the default. A click opens its page.
fn agent_row(row: Row, agents: &Entity<AgentsStore>, open: &OpenPage, cx: &App) -> Item {
    let note_said = row.note();
    let id = row.id.as_str();
    let open = {
        let (open, id) = (Rc::clone(open), row.id.clone());
        Rc::new(move |window: &mut Window, cx: &mut App| open(SettingsPage::Agent(id.clone()), window, cx))
    };
    let item = Item::new(eid("agent", id))
        .size(ItemSize::Sm)
        .title(row.name.clone())
        .on_click({
            let open = Rc::clone(&open);
            move |_, window, cx| open(window, cx)
        })
        .context_menu(agent_menu(agents, id, row.is_default, row.built_in));
    let item = match row.state {
        State::NotFound { command } => {
            item.description(rust_i18n::t!("settings.agent.not_found", command = command).into_owned())
        }
        State::Unchecked => item.description(text("settings.agent.unchecked")),
        State::Checking => {
            item.description_element(Label::secondary(text("settings.agent.checking")).id(eid("agent-checking", id)))
        }
        State::Problem(error) => item.description_element(problem_line(eid("agent-problem", id), error, cx)),
        State::Said(about) => item.description(about),
    };
    let item = match note_said {
        Some(said) => item.action(note(eid("agent-note", id), said)),
        None => item,
    };
    item.action(
        Button::icon(
            eid("agent-open", id),
            IconName::ChevronRight,
            rust_i18n::t!("settings.agent.open", agent = row.name).into_owned(),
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

/// What can be done to agent `id` from its row's menu.
fn agent_menu(
    agents: &Entity<AgentsStore>,
    id: &str,
    is_default: bool,
    built_in: bool,
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let (agents, id) = (agents.clone(), id.to_owned());
    move |_, _| {
        let mut menu = {
            let (agents, id) = (agents.clone(), id.clone());
            Menu::new().item(MenuItem::new(text("settings.agent.check")).on_click(move |_, _, cx| {
                agents.update(cx, |agents, cx| agents.check(&id, cx));
            }))
        };
        if !is_default {
            let (agents, id) = (agents.clone(), id.clone());
            menu = menu.item(
                MenuItem::new(text("settings.agent.make_default")).on_click(move |_, window, cx| {
                    let made = agents.update(cx, |agents, cx| agents.make_default(&id, cx));
                    told(made, window, cx);
                }),
            );
        }
        if !built_in {
            let (agents, id) = (agents.clone(), id.clone());
            menu = menu.separator().item(
                MenuItem::new(text("settings.agent.remove.open"))
                    .destructive()
                    .on_click(move |_, window, cx| confirm_remove_agent(&agents, &id, window, cx)),
            );
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(is_default: bool, state: State) -> Row {
        Row {
            id: "mine".into(),
            name: "Mine".into(),
            built_in: false,
            is_default,
            state,
        }
    }

    #[test]
    fn a_rows_end_says_the_default_and_what_is_not_installed() {
        let missing = || State::NotFound {
            command: "mine-acp".into(),
        };
        let note = |row: Row| row.note().map(|said| said.to_string());
        assert_eq!(note(row(false, State::Unchecked)), None);
        assert_eq!(note(row(true, State::Unchecked)).as_deref(), Some("Default"));
        assert_eq!(note(row(false, missing())).as_deref(), Some("Not installed"));
        assert_eq!(note(row(true, missing())).as_deref(), Some("Default · Not installed"));
    }
}
