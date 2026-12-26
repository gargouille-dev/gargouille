//! Adding an agent, in a dialog, and removing one the user added, once confirmed.

use gargouille_engine::NewAgent;
use gargouille_ui::tokens::Space;
use gargouille_ui::{AlertDialog, Dialog, Field, Input, InputState, open_alert_dialog, open_dialog};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Focusable as _, SharedString, WeakEntity, Window};

use super::variable::unwritten;
use crate::common::words::id_from;
use crate::pages::settings::components::column;
use crate::parts::tell::told_later;
use crate::state::AgentsStore;
use crate::text;

/// Asks before removing agent `id` from `agents`, then removes it.
pub(super) fn confirm_remove_agent(agents: &Entity<AgentsStore>, id: &str, window: &mut Window, cx: &mut App) {
    let name = agents
        .read(cx)
        .get(id)
        .map_or_else(|| id.to_owned(), |agent| agent.name.clone());
    let (agents, id) = (agents.downgrade(), id.to_owned());
    open_alert_dialog(window, cx, move |_, _| {
        let (agents, id) = (agents.clone(), id.clone());
        AlertDialog::new(
            rust_i18n::t!("settings.agent.remove.title", agent = name).into_owned(),
            text("settings.agent.remove.description"),
            text("settings.remove.ok"),
            text("dialog.cancel"),
        )
        .destructive()
        .on_confirm(move |window, cx| {
            if let Ok(removed) = agents.update(cx, |agents, cx| agents.remove(&id, cx)) {
                told_later(async move { removed.await.map_err(unwritten) }, window, cx);
            }
        })
    });
}

// Adding an agent.

/// The "add an agent" dialog's state.
struct AgentForm {
    agents: WeakEntity<AgentsStore>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    args: Entity<InputState>,
    name_error: Option<SharedString>,
    command_error: Option<SharedString>,
    /// What went wrong writing `agents.toml`.
    error: Option<SharedString>,
}

impl AgentForm {
    /// Writes the agent to `agents.toml`; true once it is there.
    fn add(&mut self, cx: &mut Context<Self>) -> bool {
        let read = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_owned();
        let (name, command, args) = (read(&self.name, cx), read(&self.command, cx), read(&self.args, cx));
        self.name_error = name.is_empty().then(|| text("settings.agent.error.name"));
        self.command_error = command.is_empty().then(|| text("settings.agent.error.command"));
        self.error = None;
        cx.notify();
        if self.name_error.is_some() || self.command_error.is_some() {
            return false;
        }
        let added = self.agents.update(cx, |agents, cx| {
            agents.change(
                |file| {
                    let taken: Vec<String> = file.config()?.agents.into_iter().map(|agent| agent.id).collect();
                    file.set_agent(&NewAgent {
                        id: id_from(&name, "agent", &taken),
                        name,
                        command,
                        args: split_args(&args),
                        env: Vec::new(),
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

/// Opens the "add an agent" dialog; once added, the agent is in `agents.toml` and the running
/// engine has it.
pub(super) fn add_agent(agents: &Entity<AgentsStore>, window: &mut Window, cx: &mut App) {
    let name = cx.new(|cx| InputState::new(window, cx));
    let command = cx.new(|cx| InputState::new(window, cx));
    let args = cx.new(|cx| InputState::new(window, cx));
    let form = cx.new(|_| AgentForm {
        agents: agents.downgrade(),
        name: name.clone(),
        command,
        args,
        name_error: None,
        command_error: None,
        error: None,
    });
    open_dialog(window, cx, move |_, _| {
        let (body, add) = (form.clone(), form.clone());
        Dialog::new(text("settings.agent.add.title"))
            .description(text("settings.agent.add.description"))
            .body(move |_, cx| render_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(text("settings.add.button"), true, move |_, window, cx| {
                let added = add.update(cx, |form, cx| form.add(cx));
                // Not added, the form says why.
                window.refresh();
                added
            })
    });
    // The first field has the focus.
    let focus = name.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
}

/// The dialog's fields.
fn render_form(form: &Entity<AgentForm>, cx: &App) -> AnyElement {
    let form = form.read(cx);
    column()
        .gap(Space::Lg)
        .child(
            Field::new("add-agent-name-field", text("settings.agent.name"))
                .error(form.name_error.clone())
                .control(Input::new("add-agent-name", &form.name, text("settings.agent.name"))),
        )
        .child(
            Field::new("add-agent-command-field", text("settings.agent.command"))
                .description(text("settings.agent.command.description"))
                .error(form.command_error.clone())
                .control(Input::new(
                    "add-agent-command",
                    &form.command,
                    text("settings.agent.command"),
                )),
        )
        .child(
            Field::new("add-agent-args-field", text("settings.agent.args"))
                .description(text("settings.agent.args.description"))
                .error(form.error.clone())
                .control(Input::new("add-agent-args", &form.args, text("settings.agent.args"))),
        )
        .into_any_element()
}

/// The arguments typed in one field, separated by spaces.
fn split_args(args: &str) -> Vec<String> {
    args.split_whitespace().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_separated_by_spaces() {
        assert_eq!(split_args("  --acp   --x 2 "), ["--acp", "--x", "2"]);
    }
}
