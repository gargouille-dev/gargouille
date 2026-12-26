//! An agent's "How it starts" (#588, variant A): its command, found in the login shell's `PATH`
//! or not, and its arguments, each edited in place, one row at a time; its environment variables,
//! one row each, with what each does and where it comes from; adding or editing one in a dialog
//! (`variable`).
//!
//! Everything is written to `agents.toml` in place. A built-in agent's entry keeps only what the
//! user changed, and each field is reset to the built-in on its own; a built-in variable is
//! changed and reset, never removed. What each agent needs (its command, arguments, variables,
//! their notes, how to install it) is data of its definition: nothing here knows one agent from
//! another. A change applies to the agent's next session; running ones keep the old settings, and
//! the section says how many do.

use gargouille_engine::{AgentConfig, AgentsConfig, EnvValue};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space, Tone, Typography, TypographyExt as _, Width};
use gargouille_ui::{
    ArgumentList, ArgumentRow, Button, ButtonVariant, Field, FoundState, Icon, IconName, IconSize, Input, InputState,
    Item, ItemGroup, KeyValueItem, Label, Menu, MenuItem, SecretValue, escape_first,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FocusHandle, Focusable as _, PathPromptOptions, SharedString,
    Task, Window, div,
};

use super::variable::{open_variable, secret_labels, take_off};
use crate::pages::settings::components::{column, eid, form_section, surface};
use crate::pages::settings::setting::Setting;
use crate::parts::tell::told;
use crate::state::AgentsStore;
use crate::text;

const COMMAND: Setting = Setting::new(
    "agent-start-command",
    "settings.agent.start.command",
    "settings.agent.start.command.words",
);
const ARGUMENTS: Setting = Setting::new(
    "agent-start-arguments",
    "settings.agent.start.arguments",
    "settings.agent.start.arguments.words",
);
const VARIABLES: Setting = Setting::new(
    "agent-start-variables-setting",
    "settings.agent.start.variables",
    "settings.agent.start.variables.words",
);

/// The settings of "How it starts", in its order.
pub(super) const SETTINGS: [Setting; 3] = [COMMAND, ARGUMENTS, VARIABLES];

/// The row of "How it starts" edited in place, if one is: the others offer no edit meanwhile.
enum Editing {
    Nothing,
    /// The command, in its field.
    Command(Entity<InputState>),
    /// The arguments, one field each, in order; whether each came with the agent.
    Arguments(Vec<(Entity<InputState>, bool)>),
}

/// What an agent page's "How it starts" holds while the user works on it: the row edited.
pub(super) struct StartEditor {
    agents: Entity<AgentsStore>,
    agent: String,
    editing: Editing,
    /// What is wrong with the row edited.
    error: Option<SharedString>,
    /// The file chooser, open.
    choosing: Option<Task<()>>,
    /// The buttons that edit the command and the arguments: each has the focus again once its row
    /// is no longer edited.
    edits_command: FocusHandle,
    edits_arguments: FocusHandle,
}

impl StartEditor {
    /// Agent `agent`'s, in `agents`.
    pub(super) fn new(agents: Entity<AgentsStore>, agent: String, cx: &App) -> Self {
        Self {
            agents,
            agent,
            editing: Editing::Nothing,
            error: None,
            choosing: None,
            edits_command: cx.focus_handle(),
            edits_arguments: cx.focus_handle(),
        }
    }

    /// The agent, as configured now.
    fn config(&self, cx: &App) -> Option<AgentConfig> {
        self.agents.read(cx).get(&self.agent).cloned()
    }

    /// Edits the command in place: its field holds the command now, and has the focus.
    fn edit_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.config(cx) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(agent.command));
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.editing = Editing::Command(input);
        self.error = None;
        cx.notify();
    }

    /// Edits the arguments in place, one field each.
    fn edit_arguments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.config(cx) else { return };
        let built_in = built_in(&agent);
        let rows = agent
            .args
            .iter()
            .map(|arg| {
                let came = built_in.is_some_and(|built_in| built_in.args.contains(arg));
                (
                    cx.new(|cx| InputState::new(window, cx).default_value(arg.clone())),
                    came,
                )
            })
            .collect::<Vec<_>>();
        if let Some((first, _)) = rows.first() {
            let focus = first.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        self.editing = Editing::Arguments(rows);
        self.error = None;
        cx.notify();
    }

    /// A new, empty argument after the others, with the focus.
    fn add_argument(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Editing::Arguments(rows) = &mut self.editing else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx));
        let focus = input.read(cx).focus_handle(cx);
        rows.push((input, false));
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Moves the argument at `from` to `to`.
    fn move_argument(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let Editing::Arguments(rows) = &mut self.editing else {
            return;
        };
        if from < rows.len() && to < rows.len() {
            let row = rows.remove(from);
            rows.insert(to, row);
            cx.notify();
        }
    }

    /// Removes the argument at `index`.
    fn remove_argument(&mut self, index: usize, cx: &mut Context<Self>) {
        let Editing::Arguments(rows) = &mut self.editing else {
            return;
        };
        if index < rows.len() {
            rows.remove(index);
            cx.notify();
        }
    }

    /// Edits no row any more, what was typed left out; the button that edited it has the focus.
    /// Whether one was edited.
    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let button = match std::mem::replace(&mut self.editing, Editing::Nothing) {
            Editing::Nothing => return false,
            Editing::Command(_) => &self.edits_command,
            Editing::Arguments(_) => &self.edits_arguments,
        };
        window.focus(button, cx);
        self.error = None;
        cx.notify();
        true
    }

    /// Writes the row edited to `agents.toml`: the value of the built-in agent is no change, and
    /// takes the file's off (the built-in one comes back).
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.config(cx) else { return };
        let built_in = built_in(&agent);
        let id = agent.id.clone();
        let saved = match &self.editing {
            Editing::Nothing => return,
            Editing::Command(input) => {
                let command = input.read(cx).value().trim().to_owned();
                if command.is_empty() {
                    self.error = Some(text("settings.agent.start.command.empty"));
                    cx.notify();
                    return;
                }
                let command = (built_in.map(|built_in| &built_in.command) != Some(&command)).then_some(command);
                self.agents.update(cx, |agents, cx| {
                    agents.change(|file| file.set_command(&id, command.as_deref()), cx)
                })
            }
            Editing::Arguments(rows) => {
                let args: Vec<String> = rows
                    .iter()
                    .map(|(input, _)| input.read(cx).value().trim().to_owned())
                    .filter(|arg| !arg.is_empty())
                    .collect();
                let args = (built_in.map(|built_in| &built_in.args) != Some(&args)).then_some(args);
                self.agents.update(cx, |agents, cx| {
                    agents.change(|file| file.set_args(&id, args.as_deref()), cx)
                })
            }
        };
        if told(saved, window, cx).is_some() {
            self.stop_editing(window, cx);
        }
    }

    /// Asks for the agent's program in the system's file chooser: in the command's field while
    /// it is edited, written as the command otherwise.
    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(text("settings.agent.start.choose.prompt")),
        });
        let window = window.window_handle();
        self.choosing = Some(cx.spawn(async move |editor, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.display().to_string();
            let _ = window.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| editor.chosen(path, window, cx));
            });
        }));
    }

    /// The file chosen: in the command's field while it is edited, written otherwise.
    fn chosen(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Editing::Command(input) = &self.editing {
            input.update(cx, |input, cx| input.set_value(path, window, cx));
            return;
        }
        let id = self.agent.clone();
        let saved = self.agents.update(cx, |agents, cx| {
            agents.change(|file| file.set_command(&id, Some(&path)), cx)
        });
        told(saved, window, cx);
    }
}

// What it shows.

/// How an agent starts, as its rows show it while none is edited.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Start {
    /// The agent's id.
    agent: String,
    command: String,
    /// The built-in agent's is another.
    command_changed: bool,
    /// Where the login shell's `PATH` has the command; `None`: it does not.
    found_at: Option<String>,
    /// How the command is installed, a command line to copy.
    install: Option<String>,
    args: Vec<String>,
    /// The built-in agent's are others.
    args_changed: bool,
    variables: Vec<Variable>,
    /// How many sessions run with old settings.
    outdated: usize,
}

/// A variable, as its row shows it.
#[derive(Debug, PartialEq, Eq)]
struct Variable {
    name: String,
    value: Shown,
    origin: Origin,
    /// What it does.
    note: Option<String>,
}

/// The value of a variable, as its row shows it.
#[derive(PartialEq, Eq)]
enum Shown {
    Plain(String),
    /// Kept in the keychain: its value once the user asked to see it.
    Secret(Option<SharedString>),
}

impl std::fmt::Debug for Shown {
    /// Never the secret.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plain(value) => f.debug_tuple("Plain").field(value).finish(),
            Self::Secret(value) => f.debug_tuple("Secret").field(&value.is_some()).finish(),
        }
    }
}

/// Where a variable comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    BuiltIn,
    Changed,
    Yours,
}

/// Where variable `name` (`value` now) comes from: the built-in agent's (`built_in`), as it
/// comes or changed, or the user's.
fn origin(built_in: Option<&AgentConfig>, name: &str, value: &EnvValue) -> Origin {
    match built_in.and_then(|built_in| built_in.env.get(name)) {
        Some(given) if given == value => Origin::BuiltIn,
        Some(_) => Origin::Changed,
        None => Origin::Yours,
    }
}

impl Start {
    /// How `agent` starts, as `agents` know now.
    pub(super) fn known(agents: &AgentsStore, agent: &AgentConfig, cx: &App) -> Self {
        Self {
            found_at: agents.found_at(&agent.id).map(|found| found.display().to_string()),
            outdated: agents.outdated(&agent.id, cx),
            ..Self::configured(agent, |name| agents.shown_secret(&agent.id, name))
        }
    }

    /// How `agent` is configured to start, the secrets the user asked to see being `shown`'s; its
    /// program not looked up.
    fn configured(agent: &AgentConfig, shown: impl Fn(&str) -> Option<SharedString>) -> Self {
        let built_in = built_in(agent);
        let variables = agent.env.iter().map(|(name, value)| Variable {
            value: match value {
                EnvValue::Plain(value) => Shown::Plain(value.clone()),
                EnvValue::Keychain(_) => Shown::Secret(shown(name)),
            },
            origin: origin(built_in, name, value),
            note: agent.notes.get(name).cloned(),
            name: name.clone(),
        });
        Self {
            agent: agent.id.clone(),
            command: agent.command.clone(),
            command_changed: built_in.is_some_and(|built_in| built_in.command != agent.command),
            found_at: None,
            install: agent.install.clone(),
            args: agent.args.clone(),
            args_changed: built_in.is_some_and(|built_in| built_in.args != agent.args),
            variables: variables.collect(),
            outdated: 0,
        }
    }
}

/// What `agent` is as it comes with Gargouille; none for one of the user's.
fn built_in(agent: &AgentConfig) -> Option<&'static AgentConfig> {
    AgentsConfig::builtin_agent(&agent.id).filter(|_| agent.built_in)
}

// Drawing it.

/// An icon in `tone` and a line after it, which wraps when it is longer than its row has room for:
/// a path is read whole.
fn status_line(icon: IconName, tone: Tone, line: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .child(Icon::new(icon).size(IconSize::Sm).tone(tone).flex_shrink_0())
        .child(div().min_w_0().child(line))
}

/// A quiet icon button at a row's end.
fn tool(id: &str, icon: IconName, label: SharedString) -> Button {
    Button::icon(SharedString::from(id.to_owned()), icon, label)
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
}

/// A row's Reset to the built-in, in sight while it differs.
fn reset_button(id: &str) -> Button {
    Button::new(SharedString::from(id.to_owned()), text("settings.agent.start.reset"))
        .leading_icon(IconName::Undo2)
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
}

/// "How it starts", as `start` says: its program (command and arguments), then its variables and
/// adding one; the setting `found` says marked.
pub(super) fn start_section(
    editor: &Entity<StartEditor>,
    start: &Start,
    found: &Entity<FoundState>,
    cx: &App,
) -> AnyElement {
    let store = &editor.read(cx).agents;
    let program = ItemGroup::new("agent-start-program", text("settings.agent.start.program"))
        .item(command_row(editor, start, COMMAND.row(found), cx))
        .item(arguments_row(editor, start, ARGUMENTS.row(found), cx));
    let variables = if start.variables.is_empty() {
        Label::secondary(text("settings.agent.start.variables.none"))
            .id("agent-start-variables-none")
            .into_any_element()
    } else {
        let rows = start.variables.iter().fold(
            ItemGroup::new("agent-start-variables", text("settings.agent.start.variables")),
            |group, variable| group.item(variable_row(store, &start.agent, variable)),
        );
        surface(
            "agent-start-variables",
            text("settings.agent.start.variables"),
            rows,
            cx,
        )
    };
    let outdated = match start.outdated {
        0 => None,
        1 => Some(text("settings.agent.start.outdated.one")),
        count => Some(
            rust_i18n::t!("settings.agent.start.outdated.other", count = count)
                .into_owned()
                .into(),
        ),
    };
    let add = {
        let (agents, id) = (store.clone(), start.agent.clone());
        Button::new("agent-start-add-variable", text("settings.agent.start.variable.add"))
            .leading_icon(IconName::Plus)
            .on_click(move |_, window, cx| open_variable(&agents, &id, None, window, cx))
    };
    form_section(
        "agent-start-section",
        text("settings.agent.start"),
        column()
            .gap(Space::Md)
            .child(Label::secondary(text("settings.agent.start.applies")).id("agent-start-applies"))
            .children(outdated.map(|line| {
                Label::new(line)
                    .id("agent-start-outdated")
                    .typography(Typography::Sm)
                    .text_color(cx.colors().warning)
            }))
            .child(
                column()
                    .gap(Space::Xs)
                    .child(Label::secondary(text("settings.agent.start.program")).id("agent-start-program-title"))
                    .child(surface(
                        "agent-start-program",
                        text("settings.agent.start.program"),
                        program,
                        cx,
                    )),
            )
            .child(
                VARIABLES.part(
                    found,
                    column()
                        .gap(Space::Xs)
                        .child(Label::secondary(VARIABLES.title()).id("agent-start-variables-title"))
                        .child(variables),
                ),
            )
            .child(div().flex().child(add)),
    )
}

/// What a row edited in place shows: `fields`, then Cancel and Save. Escape cancels too.
fn edited(editor: &Entity<StartEditor>, id: &str, fields: impl IntoElement) -> impl IntoElement {
    let (escape, cancel, save) = (editor.clone(), editor.clone(), editor.clone());
    let actions = div()
        .flex()
        .gap(Space::Sm)
        .child(
            Button::new(
                SharedString::from(format!("{id}-cancel")),
                text("settings.agent.start.cancel"),
            )
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| {
                cancel.update(cx, |editor, cx| editor.stop_editing(window, cx));
            }),
        )
        .child(
            Button::new(
                SharedString::from(format!("{id}-save")),
                text("settings.agent.start.save"),
            )
            .variant(ButtonVariant::Primary)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| save.update(cx, |editor, cx| editor.save(window, cx))),
        );
    escape_first(column(), move |window, cx| {
        escape.update(cx, |editor, cx| editor.stop_editing(window, cx))
    })
    .pt(Space::Sm)
    .gap(Space::Sm)
    .child(fields)
    .child(actions)
}

/// The command's `row`: the command, where the login shell's `PATH` found it, or that it did not
/// (how to install it, Choose a file…, Check again); edited in place.
fn command_row(editor: &Entity<StartEditor>, start: &Start, row: Item, cx: &App) -> Item {
    let state = editor.read(cx);
    if let Editing::Command(input) = &state.editing {
        let choose = editor.clone();
        // A field: its error is an alert, said with the input (as the dialogs' are).
        let control = div()
            .flex()
            .items_center()
            .gap(Space::Sm)
            .child(
                Input::new("agent-start-command-input", input, text("settings.agent.start.command"))
                    .code_font(cx)
                    .invalid(state.error.is_some())
                    .w(Width::Margin),
            )
            .child(
                Button::new("agent-start-command-choose", text("settings.agent.start.choose"))
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| {
                        choose.update(cx, |editor, cx| editor.choose_file(window, cx));
                    }),
            );
        let field = Field::new("agent-start-command-field", text("settings.agent.start.command"))
            .description(text("settings.agent.start.command.about"))
            .error(state.error.clone())
            .control(control);
        return row.description_element(edited(editor, "agent-start-command", field));
    }
    let editing_other = matches!(state.editing, Editing::Arguments(_));
    let row = row.value(start.command.clone());
    let row = if start.command_changed && !editing_other {
        let (store, id) = (state.agents.clone(), start.agent.clone());
        row.action(
            reset_button("agent-start-command-reset").on_click(move |_, window, cx| {
                let reset = store.update(cx, |agents, cx| agents.change(|file| file.set_command(&id, None), cx));
                told(reset, window, cx);
            }),
        )
    } else {
        row
    };
    let row = if editing_other {
        row
    } else {
        let edit = editor.clone();
        row.action(
            tool(
                "agent-start-command-edit",
                IconName::Pencil,
                text("settings.agent.start.command.edit"),
            )
            .track_focus(&state.edits_command)
            .on_click(move |_, window, cx| edit.update(cx, |editor, cx| editor.edit_command(window, cx))),
        )
    };
    let Some(found) = &start.found_at else {
        return not_found(row, editor, start, cx);
    };
    row.description_element(status_line(
        IconName::CircleCheck,
        Tone::Success,
        Label::secondary(rust_i18n::t!("settings.agent.start.found_at", path = found).into_owned())
            .id("agent-start-command-found"),
    ))
}

/// The command's row when the login shell's `PATH` does not have it: how to install it, Choose a
/// file…, Check again.
fn not_found(row: Item, editor: &Entity<StartEditor>, start: &Start, cx: &App) -> Item {
    let danger = cx.colors().danger;
    let install = start.install.clone().map(|install| {
        let copied = install.clone();
        div()
            .flex()
            .items_center()
            .gap(Space::Xs)
            // The command wraps, not the words before it.
            .child(
                Label::secondary(text("settings.agent.start.install"))
                    .id("agent-start-install-words")
                    .flex_shrink_0(),
            )
            .child(
                div().min_w_0().child(
                    Label::code(install)
                        .id("agent-start-install")
                        .text_color(cx.colors().muted_foreground),
                ),
            )
            .child(
                tool(
                    "agent-start-install-copy",
                    IconName::Copy,
                    text("settings.agent.start.install.copy"),
                )
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
            )
    });
    let (choose, check, id) = (editor.clone(), editor.read(cx).agents.clone(), start.agent.clone());
    row.description_element(
        column()
            .gap(Space::Xxs)
            .child(status_line(
                IconName::CircleAlert,
                Tone::Danger,
                Label::new(text("settings.agent.start.not_found"))
                    .id("agent-start-command-missing")
                    .typography(Typography::Sm)
                    .text_color(danger),
            ))
            .children(install),
    )
    .action(
        Button::new("agent-start-command-choose", text("settings.agent.start.choose"))
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| {
                choose.update(cx, |editor, cx| editor.choose_file(window, cx));
            }),
    )
    .action(
        Button::new("agent-start-command-check", text("settings.agent.check"))
            .size(ControlSize::Sm)
            .on_click(move |_, _, cx| {
                check.update(cx, |agents, cx| agents.look_again(&id, cx));
            }),
    )
}

/// The arguments' `row`: the line they make, or None; edited in place in an [`ArgumentList`].
fn arguments_row(editor: &Entity<StartEditor>, start: &Start, row: Item, cx: &App) -> Item {
    let state = editor.read(cx);
    if let Editing::Arguments(rows) = &state.editing {
        let line: Vec<String> = std::iter::once(start.command.clone())
            .chain(
                rows.iter()
                    .map(|(input, _)| input.read(cx).value().trim().to_owned())
                    .filter(|arg| !arg.is_empty()),
            )
            .collect();
        let arguments = rows.iter().map(|(input, came)| {
            let note = if *came {
                text("settings.agent.start.origin.built_in")
            } else {
                text("settings.agent.start.origin.yours")
            };
            ArgumentRow::new(input).note(note).removable(!came)
        });
        let (add, moves, remove) = (editor.clone(), editor.clone(), editor.clone());
        let list = ArgumentList::new("agent-start-argument-list", text("settings.agent.start.arguments"))
            .arguments(arguments)
            .preview(line.join(" "))
            .on_add(text("settings.agent.start.arguments.add"), move |_, window, cx| {
                add.update(cx, |editor, cx| editor.add_argument(window, cx));
            })
            .on_move(
                text("settings.agent.start.arguments.up"),
                text("settings.agent.start.arguments.down"),
                move |from, to, _, cx| moves.update(cx, |editor, cx| editor.move_argument(from, to, cx)),
            )
            .on_remove(text("settings.agent.start.arguments.remove"), move |index, _, cx| {
                remove.update(cx, |editor, cx| editor.remove_argument(index, cx));
            });
        return row.description_element(edited(editor, "agent-start-arguments", list));
    }
    let row = row.description(text("settings.agent.start.arguments.about"));
    let row = if start.args.is_empty() {
        row.value_element(
            Label::secondary(text("settings.agent.start.arguments.none")).id("agent-start-arguments-none"),
        )
    } else {
        row.value(start.args.join(" "))
    };
    if matches!(state.editing, Editing::Command(_)) {
        return row;
    }
    let row = if start.args_changed {
        let (store, id) = (state.agents.clone(), start.agent.clone());
        row.action(
            reset_button("agent-start-arguments-reset").on_click(move |_, window, cx| {
                let reset = store.update(cx, |agents, cx| agents.change(|file| file.set_args(&id, None), cx));
                told(reset, window, cx);
            }),
        )
    } else {
        row
    };
    let edit = editor.clone();
    row.action(
        tool(
            "agent-start-arguments-edit",
            IconName::Pencil,
            text("settings.agent.start.arguments.edit"),
        )
        .track_focus(&state.edits_arguments)
        .on_click(move |_, window, cx| edit.update(cx, |editor, cx| editor.edit_arguments(window, cx))),
    )
}

/// The menu of a variable from `origin`: Edit…, then Reset to the built-in for a changed one,
/// Remove for the user's own; a built-in one is never removed.
fn variable_menu(
    agents: &Entity<AgentsStore>,
    id: &str,
    name: &str,
    origin: Origin,
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let (agents, id, name) = (agents.clone(), id.to_owned(), name.to_owned());
    move |_, _| {
        let edit = {
            let (agents, id, name) = (agents.clone(), id.clone(), name.clone());
            MenuItem::new(text("settings.agent.start.variable.edit"))
                .on_click(move |_, window, cx| open_variable(&agents, &id, Some(&name), window, cx))
        };
        let menu = Menu::new().item(edit);
        let (agents, id, name) = (agents.clone(), id.clone(), name.clone());
        match origin {
            Origin::BuiltIn => menu,
            Origin::Changed => menu.item(MenuItem::new(text("settings.agent.start.reset_built_in")).on_click(
                move |_, window, cx| {
                    take_off(&agents, &id, &name, window, cx);
                },
            )),
            Origin::Yours => menu.separator().item(
                MenuItem::new(text("settings.agent.start.variable.remove"))
                    .destructive()
                    .on_click(move |_, window, cx| {
                        take_off(&agents, &id, &name, window, cx);
                    }),
            ),
        }
    }
}

/// The row of agent `id`'s `variable`: its name, note and origin, its value at its end (a secret
/// hidden, read from the keychain only once the user asks), Reset while it differs from the
/// built-in, its menu.
fn variable_row(agents: &Entity<AgentsStore>, id: &str, variable: &Variable) -> KeyValueItem {
    let name = variable.name.as_str();
    let origin = match (variable.origin, &variable.value) {
        (Origin::BuiltIn, _) => text("settings.agent.start.origin.built_in"),
        (Origin::Changed, _) => text("settings.agent.start.origin.changed"),
        (Origin::Yours, Shown::Secret(_)) => text("settings.agent.start.origin.yours_secret"),
        (Origin::Yours, Shown::Plain(_)) => text("settings.agent.start.origin.yours"),
    };
    let reset = {
        let (agents, id, name) = (agents.clone(), id.to_owned(), name.to_owned());
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            take_off(&agents, &id, &name, window, cx);
        }
    };
    let row = KeyValueItem::new(eid("agent-variable", name), name.to_owned())
        .origin(origin)
        .modified(variable.origin == Origin::Changed)
        .on_reset(text("settings.agent.start.reset"), reset)
        .menu(
            text("settings.agent.start.variable.more"),
            variable_menu(agents, id, name, variable.origin),
        );
    let row = match &variable.note {
        Some(note) => row.note(note.clone()),
        None => row,
    };
    match &variable.value {
        Shown::Plain(value) => row.value(value.clone()),
        Shown::Secret(value) => {
            let (agents, id, key) = (agents.clone(), id.to_owned(), name.to_owned());
            row.secret(
                SecretValue::new(eid("agent-variable-secret", name), secret_labels())
                    .label(name.to_owned())
                    .value(value.clone())
                    .on_toggle(move |show, _, cx| {
                        agents.update(cx, |agents, cx| agents.show_secret(&id, &key, *show, cx));
                    }),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_comes_with_the_agent_is_changed_or_is_the_users() {
        let config = AgentsConfig::parse(
            "version = 2\n[[agent]]\nid = \"claude\"\nenv = { CLAUDE_CODE_ENABLE_TODO_TOOLS = \"0\", MINE = \"1\" }\n",
        )
        .unwrap();
        let claude = config.agent("claude").unwrap();
        let built_in = AgentsConfig::builtin_agent("claude");
        let of = |name: &str| origin(built_in, name, &claude.env[name]);
        assert_eq!(of("CLAUDE_CODE_ENABLE_TODO_TOOLS"), Origin::Changed);
        assert_eq!(of("MINE"), Origin::Yours);
        let default = AgentsConfig::default();
        let claude = default.agent("claude").unwrap();
        assert_eq!(
            origin(
                built_in,
                "CLAUDE_CODE_ENABLE_TODO_TOOLS",
                &claude.env["CLAUDE_CODE_ENABLE_TODO_TOOLS"]
            ),
            Origin::BuiltIn
        );
    }

    fn configured(file: &str, id: &str) -> Start {
        let config = AgentsConfig::parse(&format!("version = 2\n[[agent]]\n{file}")).unwrap();
        Start::configured(config.agent(id).unwrap(), |name| {
            (name == "SEEN").then(|| "s3cret".into())
        })
    }

    #[test]
    fn what_differs_from_the_built_in_agent_can_be_reset() {
        let default = AgentsConfig::default();
        let as_it_comes = Start::configured(default.agent("claude").unwrap(), |_| None);
        assert!(!as_it_comes.command_changed && !as_it_comes.args_changed);
        let mine = configured(
            "id = \"claude\"\ncommand = \"/opt/claude\"\nargs = [\"--mine\"]\n",
            "claude",
        );
        assert!(mine.command_changed && mine.args_changed);
        // One the user added has nothing to go back to.
        let added = configured("id = \"mine\"\nname = \"Mine\"\ncommand = \"mine-acp\"\n", "mine");
        assert!(!added.command_changed && !added.args_changed);
    }

    #[test]
    fn a_secret_is_hidden_until_asked_for_and_never_in_what_is_logged() {
        let start = configured(
            "id = \"mine\"\nname = \"Mine\"\ncommand = \"mine-acp\"\n\
             env = { HIDDEN = { keychain = \"agent/mine/HIDDEN\" }, PLAIN = \"1\", SEEN = { keychain = \"agent/mine/SEEN\" } }\n",
            "mine",
        );
        let shown: Vec<_> = start.variables.iter().map(|variable| &variable.value).collect();
        assert_eq!(
            shown,
            [
                &Shown::Secret(None),
                &Shown::Plain("1".into()),
                &Shown::Secret(Some("s3cret".into()))
            ]
        );
        assert!(!format!("{start:?}").contains("s3cret"));
    }
}
