//! Writing an agent's environment variables, and the dialog adding or editing one, with Secret to
//! keep its value in the system keychain (written, never read back unless the user asks to see
//! it).

use gargouille_engine::{AgentsConfig, EnvValue, valid_variable_name};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{Space, Typography, TypographyExt as _};
use gargouille_ui::{
    Checkbox, Dialog, DialogHandle, Field, Input, InputEvent, InputState, Label, SecretLabels, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Focusable as _, SharedString, Subscription, WeakEntity, Window};

use crate::pages::settings::components::column;
use crate::parts::tell::{once, told};
use crate::state::{AgentsStore, Unwritten};
use crate::text;

/// What a secret's controls say.
pub(super) fn secret_labels() -> SecretLabels {
    SecretLabels::new(
        text("settings.agent.start.secret.show"),
        text("settings.agent.start.secret.hide"),
        text("settings.agent.start.secret.hidden"),
    )
}

/// Whether `name` looks like it holds a secret: a hint to tick Secret, which is never ticked for
/// the user.
fn looks_secret(name: &str) -> bool {
    ["_KEY", "_TOKEN", "_SECRET"].iter().any(|end| name.ends_with(end))
}

/// Why an agent's variables, or the secrets kept for them, are not what was asked.
pub(super) fn unwritten(why: Unwritten) -> SharedString {
    match why {
        Unwritten::Keychain(why) | Unwritten::File(why) => why,
        Unwritten::Left(why) => rust_i18n::t!("settings.agent.variable.error.forget", error = why)
            .into_owned()
            .into(),
    }
}

/// Takes agent `id`'s variable `name` off (a built-in one comes back as it is); a failure is told.
pub(super) fn take_off(agents: &Entity<AgentsStore>, id: &str, name: &str, window: &mut Window, cx: &mut App) {
    let written = agents.update(cx, |agents, cx| agents.set_variable(id, name, None, cx));
    once(
        written,
        |written, window, cx| {
            told(written.map_err(unwritten), window, cx);
        },
        window,
        cx,
    );
}

/// The dialog adding a variable, or editing one.
struct VariableForm {
    /// Its dialog, closed once it is saved, whatever is open by then.
    dialog: DialogHandle,
    agents: WeakEntity<AgentsStore>,
    agent: String,
    /// The variable edited; `None`: adding one.
    editing: Option<String>,
    /// The variable edited keeps its value in the keychain.
    was_secret: bool,
    name: Entity<InputState>,
    value: Entity<InputState>,
    /// Secret ticked.
    secret: bool,
    name_error: Option<SharedString>,
    /// What went wrong writing.
    error: Option<SharedString>,
    /// Being written: the store does it to its end, the dialog closed or not.
    writing: bool,
    _name_changes: Subscription,
}

impl VariableForm {
    /// Ticks or unticks Secret: the value's field is masked while ticked.
    fn set_secret(&mut self, secret: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.secret = secret;
        let placeholder = placeholder(self.editing.is_some() && self.was_secret, secret);
        self.value.update(cx, |value, cx| {
            value.set_masked(secret, window, cx);
            value.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    /// Checks the fields and has the variable written: a secret's value to the keychain, then its
    /// reference to `agents.toml`; a plain one to `agents.toml`, and a value the keychain kept
    /// for it removed. The dialog closes once it is ([`Self::wait`]); true when it has nothing
    /// to wait for.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.writing {
            return false;
        }
        let Some(agents) = self.agents.upgrade() else {
            return true;
        };
        let name = self.name.read(cx).value().trim().to_owned();
        let value = self.value.read(cx).value().to_string();
        let agent = agents.read(cx).get(&self.agent).cloned();
        let Some(agent) = agent else { return true };
        self.error = None;
        self.name_error = if !valid_variable_name(&name) {
            Some(text("settings.agent.variable.error.name"))
        } else if self.editing.is_none() && agent.env.contains_key(&name) {
            Some(
                rust_i18n::t!("settings.agent.variable.error.taken", agent = agent.name)
                    .into_owned()
                    .into(),
            )
        } else {
            None
        };
        cx.notify();
        if self.name_error.is_some() {
            return false;
        }
        let built_in = AgentsConfig::builtin_agent(&agent.id).filter(|_| agent.built_in);
        let id = agent.id.clone();
        if self.secret {
            // A kept secret, left empty: its value stays as it is.
            if self.was_secret && value.is_empty() {
                return true;
            }
            let written = agents.update(cx, |agents, cx| agents.keep_secret((id, name, value), cx));
            self.wait(written, window, cx);
            return false;
        }
        // The built-in agent's value is no change: the file's goes.
        let back_to_built_in =
            built_in.and_then(|built_in| built_in.env.get(&name).cloned()) == Some(EnvValue::Plain(value.clone()));
        let value = (!back_to_built_in).then_some(value);
        let written = agents.update(cx, |agents, cx| agents.set_variable(&id, &name, value, cx));
        self.wait(written, window, cx);
        false
    }

    /// Waits for what the store answers of the variable being written.
    fn wait(
        &mut self,
        written: impl Future<Output = Result<(), Unwritten>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.writing = true;
        let form = cx.weak_entity();
        let say = move |written: Result<(), Unwritten>, window: &mut Window, cx: &mut App| {
            let Some(form) = form.upgrade() else {
                // The dialog was closed meanwhile.
                told(written.map_err(unwritten), window, cx);
                return;
            };
            let error = match written {
                Ok(()) => None,
                // Written: the dialog has nothing more to do.
                Err(left @ Unwritten::Left(_)) => {
                    told::<()>(Err(unwritten(left)), window, cx);
                    None
                }
                Err(Unwritten::Keychain(why)) => Some(why),
                Err(Unwritten::File(why)) => {
                    told::<()>(Err(why), window, cx);
                    Some(text("settings.agent.variable.error.not_saved"))
                }
            };
            if error.is_none() {
                let dialog = form.read(cx).dialog.clone();
                dialog.close(window, cx);
                return;
            }
            form.update(cx, |form, cx| {
                form.writing = false;
                form.error = error;
                cx.notify();
            });
            window.refresh();
        };
        once(written, say, window, cx);
        cx.notify();
    }
}

/// What the value's field says while empty.
fn placeholder(kept_secret: bool, secret: bool) -> SharedString {
    match (kept_secret, secret) {
        (true, true) => text("settings.agent.variable.secret.kept"),
        (true, false) => text("settings.agent.variable.secret.again"),
        (false, _) => text("settings.agent.variable.value"),
    }
}

/// Opens the dialog adding a variable to agent `id`, or editing its variable `editing`: its name
/// (fixed when editing), its value (a kept secret's opens empty, never read back), Secret.
pub(super) fn open_variable(
    agents: &Entity<AgentsStore>,
    id: &str,
    editing: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(agent) = agents.read(cx).get(id).cloned() else {
        return;
    };
    let current = editing.and_then(|name| agent.env.get(name).cloned());
    let was_secret = matches!(current, Some(EnvValue::Keychain(_)));
    let shown_value = match &current {
        Some(EnvValue::Plain(value)) => value.clone(),
        _ => String::new(),
    };
    let name = cx.new(|cx| InputState::new(window, cx).default_value(editing.unwrap_or_default().to_owned()));
    let value = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(shown_value)
            .masked(was_secret)
            .placeholder(placeholder(was_secret, was_secret))
    });
    let form = cx.new(|cx| VariableForm {
        agents: agents.downgrade(),
        agent: id.to_owned(),
        editing: editing.map(str::to_owned),
        was_secret,
        name: name.clone(),
        value: value.clone(),
        secret: was_secret,
        name_error: None,
        error: None,
        writing: false,
        dialog: DialogHandle::default(),
        _name_changes: cx.subscribe(&name, |form: &mut VariableForm, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                form.name_error = None;
                cx.notify();
            }
        }),
    });
    let (title, description, ok) = if editing.is_some() {
        (
            text("settings.agent.variable.edit.title"),
            rust_i18n::t!("settings.agent.variable.edit.description", agent = agent.name).into_owned(),
            text("settings.agent.variable.edit.ok"),
        )
    } else {
        (
            text("settings.agent.variable.add.title"),
            rust_i18n::t!("settings.agent.variable.add.description", agent = agent.name).into_owned(),
            text("settings.agent.variable.add.ok"),
        )
    };
    let opened = form.clone();
    let dialog = open_dialog(window, cx, move |_, cx| {
        let (body, write) = (form.clone(), form.clone());
        let ok = if form.read(cx).writing {
            text("settings.agent.variable.writing")
        } else {
            ok.clone()
        };
        Dialog::new(title.clone())
            .description(description.clone())
            .body(move |_, cx| render_variable(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(ok, true, move |_, window, cx| {
                let written = write.update(cx, |form, cx| form.write(window, cx));
                window.refresh();
                written
            })
    });
    opened.update(cx, |form, _| form.dialog = dialog);
    let focus = if editing.is_some() { &value } else { &name };
    let focus = focus.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
}

/// The dialog's fields.
fn render_variable(form: &Entity<VariableForm>, cx: &App) -> AnyElement {
    let state = form.read(cx);
    let name = state.name.read(cx).value().trim().to_owned();
    let name_field = Field::new("agent-variable-name-field", text("settings.agent.variable.name"))
        .error(state.name_error.clone())
        .control(
            Input::new("agent-variable-name", &state.name, text("settings.agent.variable.name"))
                .code_font(cx)
                .readonly(state.editing.is_some())
                .invalid(state.name_error.is_some()),
        );
    let name_field = if looks_secret(&name) && state.name_error.is_none() && !state.secret {
        name_field.description(text("settings.agent.variable.looks_secret"))
    } else {
        name_field
    };
    let value_input = Input::new(
        "agent-variable-value",
        &state.value,
        text("settings.agent.variable.value"),
    )
    .code_font(cx);
    let value_input = if state.secret {
        value_input.secret(secret_labels())
    } else {
        value_input
    };
    let secret_about = if state.was_secret && !state.secret {
        Label::new(text("settings.agent.variable.secret.public"))
            .id("agent-variable-secret-about")
            .typography(Typography::Sm)
            .text_color(cx.colors().warning)
    } else {
        Label::secondary(text("settings.agent.variable.secret.about")).id("agent-variable-secret-about")
    };
    let toggle = form.clone();
    column()
        .gap(Space::Lg)
        .child(name_field)
        .child(
            Field::new("agent-variable-value-field", text("settings.agent.variable.value"))
                .error(state.error.clone())
                .control(value_input),
        )
        .child(
            column()
                .gap(Space::Xs)
                .child(
                    Checkbox::new("agent-variable-secret", text("settings.agent.variable.secret"))
                        .checked(state.secret)
                        .on_change(move |checked, window, cx| {
                            toggle.update(cx, |form, cx| form.set_secret(*checked, window, cx));
                        }),
                )
                .child(secret_about),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_ending_like_a_key_looks_secret() {
        for name in ["OPENCODE_API_KEY", "GH_TOKEN", "CLIENT_SECRET"] {
            assert!(looks_secret(name), "{name}");
        }
        for name in ["CLAUDE_CODE_ENABLE_TODO_TOOLS", "KEYBOARD", "TOKENS_MAX"] {
            assert!(!looks_secret(name), "{name}");
        }
    }
}
