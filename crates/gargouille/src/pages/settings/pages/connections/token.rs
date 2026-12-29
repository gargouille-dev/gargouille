//! Replacing a connection's token, adding or replacing the one it acts with, in a dialog.

use std::sync::Arc;

use gargouille_engine::{FoundLoginCli, LoginClis};
use gargouille_source::TokenUse;
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{Space, Typography, TypographyExt as _};
use gargouille_ui::{Dialog, DialogHandle, Field, Input, InputState, Label, RadioGroup, open_dialog};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Focusable as _, SharedString, Task, WeakEntity, Window};

use super::sign_in::{SignIn, login_cli_failed, sign_in_label};
use crate::pages::settings::components::{column, host};
use crate::parts::tell::{once, told};
use crate::state::ConnectionsStore;
use crate::text;

/// The dialog's state replacing a connection's token, or adding, replacing its write token.
struct TokenForm {
    /// Its dialog, closed once it is saved, whatever is open by then.
    dialog: DialogHandle,
    connections: WeakEntity<ConnectionsStore>,
    id: String,
    /// Which of its tokens: the read one, or the one it acts with.
    usage: TokenUse,
    host: String,
    token: Entity<InputState>,
    /// The forge's login tool for the connection, when it is installed.
    login_cli: Option<FoundLoginCli>,
    use_login_cli: bool,
    error: Option<SharedString>,
    saving: Option<Task<()>>,
}

/// Keeps the token `form` says for its connection, then starts the engine again on it and
/// closes the dialog; or says why not.
fn submit_token(form: &Entity<TokenForm>, window: &mut Window, cx: &mut App) {
    let state = form.read(cx);
    if state.saving.is_some() {
        return;
    }
    let token = state.token.read(cx).value().trim().to_owned();
    let cli = state.login_cli.clone().filter(|_| state.use_login_cli);
    if cli.is_none() && token.is_empty() {
        form.update(cx, |form, cx| {
            form.error = Some(text("settings.error.token"));
            cx.notify();
        });
        window.refresh();
        return;
    }
    let (connections, id, host, usage) = (
        state.connections.clone(),
        state.id.clone(),
        state.host.clone(),
        state.usage,
    );
    let weak = form.downgrade();
    let task = window.spawn(cx, async move |cx| {
        let token = match cli {
            Some(cli) => cx
                .background_spawn(async move { cli.read_token().map_err(|error| (cli.program(), error)) })
                .await
                .map_err(|(program, error)| login_cli_failed(program, &host, error)),
            None => Ok(token),
        };
        let _ = cx.update(|window, cx| match token {
            Ok(token) => {
                let kept = connections.update(cx, |connections, cx| connections.keep_token(&id, usage, token, cx));
                // Gone: Gargouille is closing.
                let Ok(kept) = kept else { return };
                once(
                    kept,
                    move |kept, window, cx| submitted_token(&weak, kept, window, cx),
                    window,
                    cx,
                );
            }
            Err(error) => submitted_token(&weak, Err(error), window, cx),
        });
    });
    form.update(cx, |form, cx| {
        form.saving = Some(task);
        cx.notify();
    });
    window.refresh();
}

/// The token `form` said was `kept`: its dialog closes, or says why not; closed meanwhile, what
/// went wrong is told all the same.
fn submitted_token(form: &WeakEntity<TokenForm>, kept: Result<(), SharedString>, window: &mut Window, cx: &mut App) {
    let dialog = form.update(cx, |form, cx| {
        form.saving = None;
        form.error = kept.as_ref().err().cloned();
        cx.notify();
        form.dialog.clone()
    });
    match dialog {
        Ok(dialog) if kept.is_ok() => dialog.close(window, cx),
        Ok(_) => window.refresh(),
        Err(_) => {
            told(kept, window, cx);
        }
    }
}

/// Opens the dialog replacing the token of connection `id`: pasted, or read from the forge's login
/// tool; the engine connects again with it.
pub(super) fn replace_token(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
    token_dialog(connections, id, TokenUse::Read, window, cx);
}

/// Opens the dialog adding (or replacing) the write token of connection `id`, the one it acts
/// with: pasted (the login tool's is the read token's), kept under `<id>:write` in the keychain;
/// the engine connects again with it.
pub(super) fn write_token(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
    token_dialog(connections, id, TokenUse::Write, window, cx);
}

fn token_dialog(connections: &Entity<ConnectionsStore>, id: &str, usage: TokenUse, window: &mut Window, cx: &mut App) {
    let (setup, connection, stored) = {
        let connections = connections.read(cx);
        (
            Arc::clone(connections.setup()),
            connections.get(id).cloned(),
            connections.has_write_token(id),
        )
    };
    let Some(connection) = connection else { return };
    let host = host(&connection.url);
    let login_cli = setup
        .kind(&connection.kind)
        .and_then(|kind| kind.login_cli(&connection.url))
        .filter(|_| usage == TokenUse::Read)
        .and_then(|cli| LoginClis::new(setup.programs.current()).find(cli));
    let token = cx.new(|cx| InputState::new(window, cx).masked(true));
    let form = cx.new(|_| TokenForm {
        connections: connections.downgrade(),
        id: id.to_owned(),
        usage,
        host: host.clone(),
        token: token.clone(),
        use_login_cli: login_cli.is_some(),
        login_cli,
        error: None,
        saving: None,
        dialog: DialogHandle::default(),
    });
    let pasted_only = !form.read(cx).use_login_cli;
    let (title, save) = match usage {
        TokenUse::Read => ("settings.token.replace.title", "settings.token.replace.save"),
        TokenUse::Write if stored => ("settings.write_token.replace.title", "settings.token.replace.save"),
        TokenUse::Write => ("settings.write_token.add.title", "settings.write_token.save"),
    };
    let title: SharedString = rust_i18n::t!(title, connection = host).into_owned().into();
    let save = text(save);
    let opened = form.clone();
    let dialog = open_dialog(window, cx, move |_, cx| {
        let (body, submit) = (form.clone(), form.clone());
        let save = if form.read(cx).saving.is_some() {
            text("settings.token.saving")
        } else {
            save.clone()
        };
        Dialog::new(title.clone())
            .body(move |_, cx| render_token_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(save, true, move |_, window, cx| {
                submit_token(&submit, window, cx);
                false
            })
    });
    opened.update(cx, |form, _| form.dialog = dialog);
    // The token field has the focus when it is shown; with the login tool chosen, the dialog
    // keeps it.
    if pasted_only {
        let focus = token.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }
}

fn render_token_form(form: &Entity<TokenForm>, cx: &App) -> AnyElement {
    let state = form.read(cx);
    let mut fields = column().gap(Space::Lg);
    if let Some(cli) = &state.login_cli {
        let program = cli.program();
        let choice = RadioGroup::new("token-choice", text("settings.sign_in"))
            .option(sign_in_label(SignIn::LoginCli, program))
            .option(sign_in_label(SignIn::Token, program))
            .selected(Some(usize::from(!state.use_login_cli)))
            .on_change({
                let form = form.clone();
                move |index, window, cx| {
                    form.update(cx, |form, cx| {
                        form.use_login_cli = *index == 0;
                        form.error = None;
                        cx.notify();
                    });
                    window.refresh();
                }
            });
        fields = fields.child(Field::new("token-auth", text("settings.sign_in")).control(choice));
    }
    let pasted = !state.use_login_cli || state.login_cli.is_none();
    fields
        .when(pasted, |fields| {
            fields.child(
                Field::new("token-field", text("settings.token"))
                    .description(text(if state.usage == TokenUse::Write {
                        "settings.write_token.description"
                    } else {
                        "settings.token.description"
                    }))
                    .error(state.error.clone())
                    .control(Input::new("token-input", &state.token, text("settings.token"))),
            )
        })
        .when(!pasted, |fields| {
            fields.children(state.error.clone().map(|error| {
                Label::new(error)
                    .id("token-error")
                    .typography(Typography::Sm)
                    .text_color(cx.colors().danger)
            }))
        })
        .into_any_element()
}
