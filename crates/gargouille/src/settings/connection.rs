//! Adding a connection, in a dialog: its kind, its address, how Gargouille signs in (the forge's
//! login tool, a token, or no account); its name under "Advanced", made from the address. And
//! replacing a connection's token.

use std::sync::Arc;

use gargouille_engine::{FoundLoginCli, LoginCliError, LoginClis, NewConnection};
use gargouille_source::{Account, Auth, Scopes, TokenUse};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use gargouille_ui::{
    Button, Collapsible, Dialog, DialogHandle, Field, Input, InputEvent, InputState, Label, RadioGroup, Toggle,
    ToggleGroup, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, SharedString, Subscription, Task, WeakEntity, Window, div,
};

use super::components::column;
use super::host;
use crate::state::ConnectionsStore;
use crate::tell::{once, told};
use crate::{Setup, text};

/// How the connection signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignIn {
    /// With the token of the forge's login tool (`gh`, `glab`), read once.
    LoginCli,
    /// With a token pasted.
    Token,
    /// Without an account: public data only.
    NoAccount,
}

/// Where the token of a connection being added comes from.
enum TokenFrom {
    Typed(String),
    LoginCli { cli: FoundLoginCli, host: String },
    Nowhere,
}

/// A token read from the login tool for a test: the one added after, for the same kind and
/// address, so the tool runs once.
struct ReadToken {
    kind: String,
    url: String,
    token: String,
}

/// The site most connections of a kind use, to start from.
fn default_url(kind: &str) -> &'static str {
    match kind {
        "github" => "https://github.com",
        "gitlab" => "https://gitlab.com",
        _ => "https://",
    }
}

/// A name for a connection to `url` (of kind `kind`), not among `taken`: `https://github.com` →
/// `github`, `https://gitlab.example.com` → `gitlab-example`, then `github-2`…
fn suggest_name(url: &str, kind: &str, taken: &[String]) -> String {
    let host = host(url);
    let host = host.split(['/', ':']).next().unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    let mut parts: Vec<&str> = host.split('.').filter(|part| !part.is_empty()).collect();
    if parts.len() > 1 {
        // The top-level domain says nothing of the connection.
        parts.pop();
    }
    let mut base = String::new();
    for c in parts.join("-").chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c.to_ascii_lowercase());
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = match base.trim_matches('-') {
        "" => kind.to_owned(),
        base => base.to_owned(),
    };
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// The "add a connection" dialog's state.
struct ConnectionForm {
    /// Its dialog, closed once it is saved, whatever is open by then.
    dialog: DialogHandle,
    connections: WeakEntity<ConnectionsStore>,
    setup: Arc<Setup>,
    /// The kinds, in the order shown: their id and name.
    kinds: Vec<(&'static str, SharedString)>,
    kind: usize,
    url: Entity<InputState>,
    name: Entity<InputState>,
    email: Entity<InputState>,
    token: Entity<InputState>,
    /// The name last made from the address: replaced as the address changes, unless the user
    /// wrote another.
    suggested: String,
    sign_in: SignIn,
    /// Whether the user chose how to sign in: the login tool is no longer chosen for them.
    sign_in_chosen: bool,
    /// The forge's login tool for the kind and address, when it is installed.
    login_cli: Option<FoundLoginCli>,
    /// Where the login tools are, each looked up once.
    login_clis: LoginClis,
    advanced: bool,
    url_error: Option<SharedString>,
    name_error: Option<SharedString>,
    sign_in_error: Option<SharedString>,
    /// What went wrong saving: the file, the keychain.
    error: Option<SharedString>,
    /// Reading the token and saving; the dialog waits for it.
    saving: Option<Task<()>>,
    /// What the last test said: who it signs in as and whether it can act, or why not.
    tested: Option<Result<Account, SharedString>>,
    /// Testing the connection as the form describes it.
    testing: Option<Task<()>>,
    /// The token the login tool gave for the last test.
    read_token: Option<ReadToken>,
    _subscriptions: Vec<Subscription>,
}

impl ConnectionForm {
    fn kind_id(&self) -> &'static str {
        self.kinds.get(self.kind).map_or("", |(id, _)| id)
    }

    fn taken(&self, cx: &App) -> Vec<String> {
        self.connections.upgrade().map_or_else(Vec::new, |connections| {
            connections
                .read(cx)
                .all()
                .iter()
                .map(|connection| connection.id.clone())
                .collect()
        })
    }

    /// The ways to sign in offered, as a choice: the login tool and a token when the tool is
    /// installed; a token or no account for a kind read without one; none, a token being the
    /// only way, otherwise.
    fn offered(&self) -> Vec<SignIn> {
        let public = self
            .setup
            .kind(self.kind_id())
            .is_some_and(|kind| kind.reads_without_account());
        if self.login_cli.is_some() {
            vec![SignIn::LoginCli, SignIn::Token]
        } else if public {
            vec![SignIn::Token, SignIn::NoAccount]
        } else {
            Vec::new()
        }
    }

    /// The form changed: what a test said no longer holds.
    fn forget_test(&mut self) {
        self.tested = None;
        self.testing = None;
    }

    /// The address changed, or the kind: a name made from it, unless the user wrote one; the
    /// login tool for its host.
    fn address_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().trim().to_owned();
        let name = self.name.read(cx).value().trim().to_owned();
        if name == self.suggested {
            let suggested = suggest_name(&url, self.kind_id(), &self.taken(cx));
            self.name
                .update(cx, |input, cx| input.set_value(suggested.clone(), window, cx));
            self.suggested = suggested;
        }
        self.login_cli = self.find_login_cli(cx);
        if self.login_cli.is_some() && !self.sign_in_chosen {
            self.sign_in = SignIn::LoginCli;
        } else if !self.offered().contains(&self.sign_in) {
            self.sign_in = SignIn::Token;
        }
        self.url_error = None;
        self.forget_test();
        cx.notify();
    }

    /// The login tool for the kind and address as they are now, if it is installed (its program
    /// looked up the first time only): on each change, never while drawing.
    fn find_login_cli(&mut self, cx: &App) -> Option<FoundLoginCli> {
        let url = self.url.read(cx).value().trim().to_owned();
        let cli = self.setup.kind(self.kind_id())?.login_cli(&url)?;
        self.login_clis.find(cli)
    }

    fn set_kind(&mut self, kind: usize, window: &mut Window, cx: &mut Context<Self>) {
        if kind == self.kind || kind >= self.kinds.len() {
            return;
        }
        self.kind = kind;
        let url = default_url(self.kind_id());
        self.url.update(cx, |input, cx| input.set_value(url, window, cx));
        self.address_changed(window, cx);
    }

    /// The connection the form describes, checked against `sources.toml`, and where its token
    /// comes from; `None` with the reasons shown when it cannot be added.
    fn adding(&mut self, cx: &mut Context<Self>) -> Option<(NewConnection, TokenFrom)> {
        let (connection, token) = self.checked(cx)?;
        let can_add = self
            .connections
            .read_with(cx, |connections, _| connections.can_add(&connection));
        match can_add {
            Ok(Err(error)) => {
                self.error = Some(error);
                None
            }
            // Gone: Gargouille is closing.
            Ok(Ok(())) | Err(_) => Some((connection, token)),
        }
    }

    /// The connection the form describes, its fields checked, and where its token comes from;
    /// `None` with the reasons shown when they are wrong.
    fn checked(&mut self, cx: &mut Context<Self>) -> Option<(NewConnection, TokenFrom)> {
        let read = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_owned();
        let kind = self.kind_id().to_owned();
        let (url, id, email, token) = (
            read(&self.url, cx),
            read(&self.name, cx),
            read(&self.email, cx),
            read(&self.token, cx),
        );
        self.url_error =
            (!url.starts_with("https://") || url.len() <= "https://".len()).then(|| text("settings.error.url"));
        self.name_error = (id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .then(|| text("settings.error.id"));
        self.sign_in_error = (self.sign_in == SignIn::Token && token.is_empty()).then(|| text("settings.error.token"));
        self.error = None;
        if self.name_error.is_some() {
            // Where it can be seen.
            self.advanced = true;
        }
        cx.notify();
        if self.url_error.is_some() || self.name_error.is_some() || self.sign_in_error.is_some() {
            return None;
        }
        let token = match self.sign_in {
            SignIn::Token => TokenFrom::Typed(token),
            SignIn::NoAccount => TokenFrom::Nowhere,
            SignIn::LoginCli => match &self.read_token {
                // Read for a test of this very connection: the tool is not asked twice.
                Some(read) if read.kind == kind && read.url == url => TokenFrom::Typed(read.token.clone()),
                _ => {
                    // Asked for the address as it is now: the one shown may have been found for
                    // another.
                    let Some(cli) = self.find_login_cli(cx) else {
                        self.sign_in = SignIn::Token;
                        return None;
                    };
                    TokenFrom::LoginCli { cli, host: host(&url) }
                }
            },
        };
        let mut options = Vec::new();
        let kind_options = self.setup.kind(&kind).map_or(&[][..], |kind| kind.connection_options());
        if kind_options.contains(&"email") && self.sign_in != SignIn::NoAccount && !email.is_empty() {
            options.push(("email".to_owned(), email));
        }
        let connection = NewConnection {
            id,
            kind,
            url,
            auth: if self.sign_in == SignIn::NoAccount {
                Auth::None
            } else {
                Auth::Token
            },
            options,
        };
        Some((connection, token))
    }
}

/// Why a connection could not be saved: its sign-in (the login tool), or the rest.
enum Failed {
    SignIn(SharedString),
    Saving(SharedString),
}

/// The message for a login tool that gave no token for `host`.
fn login_cli_failed(program: &str, host: &str, error: LoginCliError) -> SharedString {
    let message = match error {
        LoginCliError::NoLogin { said } => {
            tracing::info!(program, said, "no login for the connection's host");
            rust_i18n::t!("settings.error.no_login", program = program, host = host)
        }
        LoginCliError::Run(error) => rust_i18n::t!("settings.error.login_cli", error = error),
    };
    message.into_owned().into()
}

/// Adds the connection `form` describes: reads its token (the login tool's, off the UI thread),
/// keeps it, writes `sources.toml`, starts the engine again and closes the dialog; or says why
/// not, the dialog staying open.
fn submit(form: &Entity<ConnectionForm>, window: &mut Window, cx: &mut App) {
    if form.read(cx).saving.is_some() {
        return;
    }
    let Some((connection, token)) = form.update(cx, |form, cx| form.adding(cx)) else {
        window.refresh();
        return;
    };
    let (connections, weak) = (form.read(cx).connections.clone(), form.downgrade());
    let task = window.spawn(cx, async move |cx| {
        let token = match token {
            TokenFrom::Typed(token) => Ok(Some(token)),
            TokenFrom::Nowhere => Ok(None),
            TokenFrom::LoginCli { cli, host } => cx
                .background_spawn(async move { cli.read_token().map_err(|error| (cli.program(), error)) })
                .await
                .map(Some)
                .map_err(|(program, error)| Failed::SignIn(login_cli_failed(program, &host, error))),
        };
        let _ = cx.update(|window, cx| match token {
            Ok(token) => {
                let added = connections.update(cx, |connections, cx| connections.add(connection, token, cx));
                // Gone: Gargouille is closing.
                let Ok(added) = added else { return };
                let say = move |added: Result<(), SharedString>, window: &mut Window, cx: &mut App| {
                    submitted(&weak, added.map_err(Failed::Saving), window, cx);
                };
                once(added, say, window, cx);
            }
            Err(failed) => submitted(&weak, Err(failed), window, cx),
        });
    });
    form.update(cx, |form, cx| {
        form.saving = Some(task);
        cx.notify();
    });
    window.refresh();
}

/// The connection `form` described was `added`: its dialog closes, or says why not; closed
/// meanwhile, what went wrong is told all the same.
fn submitted(form: &WeakEntity<ConnectionForm>, added: Result<(), Failed>, window: &mut Window, cx: &mut App) {
    let dialog = form.update(cx, |form, cx| {
        form.saving = None;
        match &added {
            Err(Failed::SignIn(error)) => form.sign_in_error = Some(error.clone()),
            Err(Failed::Saving(error)) => form.error = Some(error.clone()),
            Ok(()) => {}
        }
        cx.notify();
        form.dialog.clone()
    });
    match dialog {
        Ok(dialog) if added.is_ok() => dialog.close(window, cx),
        Ok(_) => window.refresh(),
        Err(_) => {
            told(
                added.map_err(|(Failed::SignIn(why) | Failed::Saving(why))| why),
                window,
                cx,
            );
        }
    }
}

/// Tests the connection `form` describes, as it is: reads its token (the login tool's once, kept
/// for the Add that follows), asks the running engine who it signs in as, and says it. Nothing
/// is written.
fn test(form: &Entity<ConnectionForm>, window: &mut Window, cx: &mut App) {
    if form.read(cx).testing.is_some() || form.read(cx).saving.is_some() {
        return;
    }
    let Some((connection, token)) = form.update(cx, |form, cx| form.checked(cx)) else {
        window.refresh();
        return;
    };
    let connections = form.read(cx).connections.clone();
    if !connections
        .read_with(cx, |connections, _| connections.has_engine())
        .unwrap_or(false)
    {
        form.update(cx, |form, cx| {
            form.tested = Some(Err(text("settings.check.no_engine")));
            cx.notify();
        });
        window.refresh();
        return;
    }
    let config = connection.config();
    let (kind, url) = (connection.kind, connection.url);
    let weak = form.downgrade();
    let task = window.spawn(cx, async move |cx| {
        let from_cli = matches!(token, TokenFrom::LoginCli { .. });
        let token = match token {
            TokenFrom::Typed(token) => Ok(Some(token)),
            TokenFrom::Nowhere => Ok(None),
            TokenFrom::LoginCli { cli, host } => cx
                .background_spawn(async move { cli.read_token().map_err(|error| (cli.program(), error)) })
                .await
                .map(Some)
                .map_err(|(program, error)| login_cli_failed(program, &host, error)),
        };
        let read = token.as_ref().ok().cloned().flatten().filter(|_| from_cli);
        let tested = match token {
            Ok(token) => {
                let asked = connections.read_with(cx, |connections, cx| connections.test_new(config, token, cx));
                match asked.ok().flatten() {
                    Some(asked) => asked.await.map_err(|error| SharedString::from(error.to_string())),
                    None => Err(text("settings.check.no_engine")),
                }
            }
            Err(error) => Err(error),
        };
        let _ = cx.update(|window, cx| {
            let _ = weak.update(cx, |form, cx| {
                form.testing = None;
                if let Some(token) = read {
                    form.read_token = Some(ReadToken { kind, url, token });
                }
                form.tested = Some(tested);
                cx.notify();
            });
            window.refresh();
        });
    });
    form.update(cx, |form, cx| {
        form.tested = None;
        form.testing = Some(task);
        cx.notify();
    });
    window.refresh();
}

/// Opens the "add a connection" dialog over the window; once added, the connection is in
/// `sources.toml` and the engine starts again on it.
pub fn add_connection(connections: &Entity<ConnectionsStore>, window: &mut Window, cx: &mut App) {
    let setup = Arc::clone(connections.read(cx).setup());
    let kinds: Vec<(&'static str, SharedString)> = setup
        .kinds
        .iter()
        .map(|kind| (kind.id(), SharedString::from(kind.identity().name)))
        .collect();
    let first = kinds.first().map_or("", |(id, _)| id);
    let url = cx.new(|cx| InputState::new(window, cx).default_value(default_url(first)));
    let name = cx.new(|cx| InputState::new(window, cx));
    let email = cx.new(|cx| InputState::new(window, cx).placeholder("me@example.com"));
    let token = cx.new(|cx| InputState::new(window, cx).masked(true));
    let programs = setup.programs.current();
    let form = cx.new(|cx| {
        let subscriptions = vec![
            cx.subscribe_in(
                &url,
                window,
                |form: &mut ConnectionForm, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        form.address_changed(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &token,
                window,
                |form: &mut ConnectionForm, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        form.sign_in_error = None;
                        form.forget_test();
                        cx.notify();
                    }
                },
            ),
        ];
        let mut form = ConnectionForm {
            connections: connections.downgrade(),
            setup,
            kinds,
            kind: 0,
            url: url.clone(),
            name,
            email,
            token,
            suggested: String::new(),
            sign_in: SignIn::Token,
            sign_in_chosen: false,
            login_cli: None,
            login_clis: LoginClis::new(programs),
            advanced: false,
            url_error: None,
            name_error: None,
            sign_in_error: None,
            error: None,
            saving: None,
            dialog: DialogHandle::default(),
            tested: None,
            testing: None,
            read_token: None,
            _subscriptions: subscriptions,
        };
        form.address_changed(window, cx);
        form
    });
    let opened = form.clone();
    let dialog = open_dialog(window, cx, move |_, cx| {
        let (body, add) = (form.clone(), form.clone());
        let saving = form.read(cx).saving.is_some();
        Dialog::new(text("settings.add"))
            .body(move |_, cx| render_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(
                text(if saving {
                    "settings.add.adding"
                } else {
                    "settings.add.button"
                }),
                true,
                move |_, window, cx| {
                    submit(&add, window, cx);
                    false
                },
            )
    });
    opened.update(cx, |form, _| form.dialog = dialog);
    // The first field to type in has the focus.
    let focus = url.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
}

/// What a way of signing in is called, `program` being the login tool's.
fn sign_in_label(sign_in: SignIn, program: &str) -> SharedString {
    match sign_in {
        SignIn::LoginCli => rust_i18n::t!("settings.token.from_cli", program = program)
            .into_owned()
            .into(),
        SignIn::Token => text("settings.sign_in.token"),
        SignIn::NoAccount => text("settings.sign_in.none"),
    }
}

/// The kinds to choose from, side by side, `state`'s pressed.
fn kind_toggles(form: &Entity<ConnectionForm>, state: &ConnectionForm) -> ToggleGroup {
    state.kinds.iter().enumerate().fold(
        ToggleGroup::new("add-kind", text("settings.kind"))
            .single(true)
            .segmented(true)
            .outline(true)
            .on_click({
                let form = form.clone();
                move |pressed: &Vec<bool>, window, cx| {
                    if let Some(kind) = pressed.iter().position(|pressed| *pressed) {
                        form.update(cx, |form, cx| form.set_kind(kind, window, cx));
                    }
                    window.refresh();
                }
            }),
        |group, (index, (_, name))| {
            group.child(Toggle::new(("add-kind", index), name.clone()).checked(index == state.kind))
        },
    )
}

/// What to say of a kind's token under its field: the scopes it needs, when the kind says.
fn token_hint(kind: &str) -> SharedString {
    let key = format!("settings.token.hint.{kind}");
    let hint = rust_i18n::t!(&key).into_owned();
    if hint == key {
        text("settings.token.description")
    } else {
        hint.into()
    }
}

/// How the connection signs in: the choice offered (if any), what it means, the token and the
/// email it needs.
fn sign_in_fields(form: &Entity<ConnectionForm>, state: &ConnectionForm) -> Vec<AnyElement> {
    let program = state.login_cli.as_ref().map_or("", FoundLoginCli::program);
    let offered = state.offered();
    let token = state.sign_in == SignIn::Token;
    let mut fields = Vec::new();
    if !offered.is_empty() {
        let choice = offered
            .iter()
            .fold(
                RadioGroup::new("add-auth-choice", text("settings.sign_in")),
                |group, way| group.option(sign_in_label(*way, program)),
            )
            .selected(offered.iter().position(|way| *way == state.sign_in))
            .on_change({
                let (form, offered) = (form.clone(), offered.clone());
                move |index, window, cx| {
                    if let Some(way) = offered.get(*index).copied() {
                        form.update(cx, |form, cx| {
                            form.sign_in = way;
                            form.sign_in_chosen = true;
                            form.sign_in_error = None;
                            form.forget_test();
                            cx.notify();
                        });
                    }
                    window.refresh();
                }
            });
        let field = Field::new("add-auth", text("settings.sign_in"))
            .error(state.sign_in_error.clone().filter(|_| !token))
            .control(choice);
        let field = match state.sign_in {
            SignIn::LoginCli => {
                field.description(rust_i18n::t!("settings.sign_in.cli.description", program = program).into_owned())
            }
            SignIn::NoAccount => field.description(text("settings.sign_in.none.description")),
            SignIn::Token => field,
        };
        fields.push(field.into_any_element());
    }
    if token {
        fields.push(
            Field::new("add-token-field", text("settings.token"))
                .description(token_hint(state.kind_id()))
                .error(state.sign_in_error.clone())
                .control(Input::new("add-token-input", &state.token, text("settings.token")))
                .into_any_element(),
        );
        let wants_email = state
            .setup
            .kind(state.kind_id())
            .is_some_and(|kind| kind.connection_options().contains(&"email"));
        if wants_email {
            fields.push(
                Field::new("add-email-field", text("settings.email"))
                    .description(text("settings.email.description"))
                    .control(Input::new("add-email-input", &state.email, text("settings.email")))
                    .into_any_element(),
            );
        }
    }
    fields
}

/// Testing the connection before adding it, and what the test said.
fn test_row(form: &Entity<ConnectionForm>, state: &ConnectionForm, cx: &App) -> AnyElement {
    let said = state.tested.clone().map(|tested| match tested {
        Ok(account) => Label::new(signed_as(&account))
            .id("add-test-result")
            .typography(Typography::Sm),
        Err(error) => Label::new(error)
            .id("add-test-result")
            .typography(Typography::Sm)
            .text_color(cx.colors().danger),
    });
    let form = form.clone();
    div()
        .flex()
        .items_center()
        .gap(Space::Md)
        .child(
            Button::new("add-test", text("settings.check"))
                .size(ControlSize::Sm)
                .loading(state.testing.is_some())
                .on_click(move |_, window, cx| test(&form, window, cx)),
        )
        .children(said)
        .into_any_element()
}

/// The dialog's fields.
fn render_form(form: &Entity<ConnectionForm>, cx: &App) -> AnyElement {
    let state = form.read(cx);
    column()
        .gap(Space::Lg)
        .child(Field::new("add-kind-field", text("settings.kind")).control(kind_toggles(form, state)))
        .child(
            Field::new("add-url-field", text("settings.url"))
                .error(state.url_error.clone())
                .control(Input::new("add-url-input", &state.url, text("settings.url"))),
        )
        .children(sign_in_fields(form, state))
        // Without an account there is nobody to sign in as: nothing to test.
        .children((state.sign_in != SignIn::NoAccount).then(|| test_row(form, state, cx)))
        .child(
            Collapsible::new("add-advanced", text("settings.advanced"))
                .open(state.advanced)
                .on_toggle({
                    let form = form.clone();
                    move |open, window, cx| {
                        form.update(cx, |form, cx| {
                            form.advanced = *open;
                            cx.notify();
                        });
                        window.refresh();
                    }
                })
                .content(
                    Field::new("add-name-field", text("settings.id"))
                        .description(text("settings.id.description"))
                        .error(state.name_error.clone())
                        .control(Input::new("add-name-input", &state.name, text("settings.id"))),
                ),
        )
        .children(state.error.clone().map(|error| {
            Label::new(error)
                .id("add-error")
                .typography(Typography::Sm)
                .text_color(cx.colors().danger)
        }))
        .into_any_element()
}

/// What a token test of the add dialog says: "Signed in as octo-dev · read only · missing repo".
/// The token both reads and acts: what it lacks for either is said.
fn signed_as(account: &Account) -> SharedString {
    let access = match (account.can_write(), &account.scopes) {
        (Some(true), _) => Some(text("settings.test.write")),
        (Some(false), _) => Some(text("settings.test.read")),
        (None, Scopes::FineGrained) => Some(text("settings.test.fine_grained")),
        (None, _) => None,
    };
    let mut line = if let Some(access) = access {
        rust_i18n::t!("settings.test.signed", login = account.login, access = access)
    } else {
        rust_i18n::t!("settings.test.signed_only", login = account.login)
    }
    .into_owned();
    let missing: Vec<String> = account
        .missing_to_read
        .iter()
        .chain(&account.missing_to_write)
        .cloned()
        .collect();
    if let Some(missing) = super::page::missing(&missing) {
        line = format!("{line} · {missing}");
    }
    line.into()
}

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
/// tool; the engine starts again on it.
pub(super) fn replace_token(connections: &Entity<ConnectionsStore>, id: &str, window: &mut Window, cx: &mut App) {
    token_dialog(connections, id, TokenUse::Read, window, cx);
}

/// Opens the dialog adding (or replacing) the write token of connection `id`, the one it acts
/// with: pasted (the login tool's is the read token's), kept under `<id>:write` in the keychain;
/// the engine starts again on it.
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
    let dialog = open_dialog(window, cx, move |_, _| {
        let (body, submit) = (form.clone(), form.clone());
        Dialog::new(title.clone())
            .body(move |_, cx| render_token_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(save.clone(), true, move |_, window, cx| {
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

#[cfg(test)]
mod tests {
    use super::suggest_name;

    #[test]
    fn a_name_is_made_from_the_address_and_is_not_taken() {
        assert_eq!(suggest_name("https://github.com", "github", &[]), "github");
        assert_eq!(
            suggest_name("https://gitlab.example.com/", "gitlab", &[]),
            "gitlab-example"
        );
        assert_eq!(suggest_name("https://www.example.org", "jira", &[]), "example");
        assert_eq!(suggest_name("https://", "jira", &[]), "jira");
        let taken = vec!["github".to_owned()];
        assert_eq!(suggest_name("https://github.com", "github", &taken), "github-2");
    }
}
