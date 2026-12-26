//! The AI providers in the settings, over what is known of them (`state::ProvidersStore`): what
//! their tests found in words, the models the briefs' select offers, adding and editing one in a
//! dialog, testing it before, and removing one.

use std::collections::HashSet;

use gargouille_engine::{
    ApiForm, ApiKey, FormTest, KeyChange, KnownProvider, ModelChoice, NewProvider, ProviderTest, normalize_url,
};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use gargouille_ui::{
    AlertDialog, Button, Checkbox, Dialog, DialogHandle, Field, IconName, Input, InputEvent, InputState, Label,
    SearchableListItem, open_alert_dialog, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, SharedString, Subscription, Task, WeakEntity, Window, div,
};

use super::components::column;
use crate::state::{ProviderCheck, ProvidersStore};
use crate::tell::{once, told, told_later};
use crate::text;

/// The API forms in the order they are shown, as the mockups show them: Anthropic's first.
pub(super) const SHOWN_FORMS: [ApiForm; 2] = [ApiForm::Anthropic, ApiForm::OpenAi];

/// An API form's name: "OpenAI API".
pub(super) fn form_name(form: ApiForm) -> SharedString {
    text(match form {
        ApiForm::OpenAi => "settings.provider.form.openai",
        ApiForm::Anthropic => "settings.provider.form.anthropic",
    })
}

/// "1 model", "13 models".
pub(super) fn models(count: usize) -> String {
    if count == 1 {
        rust_i18n::t!("settings.provider.models.one", count = count).into_owned()
    } else {
        rust_i18n::t!("settings.provider.models.other", count = count).into_owned()
    }
}

/// What a test found for a form, in a few words: "13 models", "the key was refused".
pub(super) fn form_said(test: &FormTest) -> String {
    match test {
        FormTest::Speaks { models: found } => models(found.len()),
        FormTest::KeyRefused { .. } => text("settings.provider.test.key_refused").to_string(),
        FormTest::NotFound => text("settings.provider.test.not_found").to_string(),
        FormTest::RateLimited => text("settings.provider.test.rate_limited").to_string(),
        FormTest::Unreachable { message } => {
            rust_i18n::t!("settings.provider.test.unreachable", error = message).into_owned()
        }
        FormTest::Unexpected { message } => {
            rust_i18n::t!("settings.provider.test.unexpected", error = message).into_owned()
        }
        FormTest::NotTried { message } => {
            rust_i18n::t!("settings.provider.test.not_tried", error = message).into_owned()
        }
    }
}

/// Why a provider speaks no form, from what the test found: the most telling form's reason (a
/// refused key before a listing not found).
pub(super) fn why_not(test: &ProviderTest) -> String {
    let rank = |found: &FormTest| match found {
        FormTest::KeyRefused { .. } => 0,
        FormTest::NotTried { .. } => 1,
        FormTest::Unreachable { .. } => 2,
        FormTest::RateLimited => 3,
        FormTest::Unexpected { .. } => 4,
        FormTest::NotFound | FormTest::Speaks { .. } => 5,
    };
    SHOWN_FORMS
        .into_iter()
        .map(|form| test.form(form))
        .min_by_key(|found| rank(found))
        .map_or_else(String::new, form_said)
}

/// Where a provider is, without its scheme: `https://llm.example.com` → `llm.example.com`.
pub(super) fn endpoint(url: &str) -> String {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    rest.trim_end_matches('/').to_owned()
}

/// A model the briefs' select offers: "Acme gateway · claude-b"; or none, "None".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelOption {
    title: SharedString,
    choice: Option<ModelChoice>,
}

impl SearchableListItem for ModelOption {
    type Value = Option<ModelChoice>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.choice
    }
}

/// What the briefs' select offers: none first, then each provider's models, in the providers'
/// order, as its last test listed them form by form (a model listed in two forms once, in the
/// first); the one chosen among them even when no test lists it. Also the option to show as chosen.
pub(super) fn model_options(store: &ProvidersStore) -> (Vec<ModelOption>, Option<ModelChoice>) {
    let providers = match store.all() {
        Some(Ok(providers)) if !providers.is_empty() => providers,
        // Nothing to choose from: the select says so.
        _ => return (Vec::new(), None),
    };
    let chosen = store.own_model();
    let mut options = vec![ModelOption {
        title: text("settings.providers.model.none"),
        choice: None,
    }];
    let mut shown = None;
    for configured in providers {
        let provider = &configured.provider;
        let mut listed: Vec<ModelChoice> = Vec::new();
        if let Some(ProviderCheck::Tested(test)) = store.check_of(&provider.id) {
            let mut seen = HashSet::new();
            for form in SHOWN_FORMS {
                let FormTest::Speaks { models: found } = test.form(form) else {
                    continue;
                };
                for model in found {
                    if seen.insert(model.as_str()) {
                        listed.push(ModelChoice {
                            provider: provider.id.clone(),
                            model: model.clone(),
                            form: Some(form),
                            max_tokens: None,
                        });
                    }
                }
            }
        }
        if let Some(chosen) = chosen.filter(|chosen| chosen.provider == provider.id) {
            match listed.iter().position(|listed| listed.model == chosen.model) {
                // As written: choosing it again writes nothing.
                Some(at) => listed[at] = chosen.clone(),
                None => listed.push(chosen.clone()),
            }
            shown = Some(chosen.clone());
        }
        options.extend(listed.into_iter().map(|choice| ModelOption {
            title: format!("{} · {}", provider.name, choice.model).into(),
            choice: Some(choice),
        }));
    }
    (options, shown)
}

/// Asks before removing provider `id` from `providers`, then removes it and its key.
pub fn confirm_remove_provider(providers: &Entity<ProvidersStore>, id: &str, window: &mut Window, cx: &mut App) {
    let name = providers
        .read(cx)
        .get(id)
        .map_or_else(|| id.to_owned(), |provider| provider.provider.name.clone());
    let mut description = text("settings.provider.remove.description").to_string();
    // Removing it here never revokes a key its provider minted: only its owner can, there.
    let signed_in = providers
        .read(cx)
        .get(id)
        // Without its key, there is nothing to manage there, and no menu entry to point at.
        .filter(|provider| provider.has_key)
        .and_then(|provider| provider.provider.sign_in.as_deref())
        .and_then(KnownProvider::by_id);
    if let Some(known) = signed_in {
        description.push(' ');
        description.push_str(&rust_i18n::t!(
            "settings.provider.remove.signed_in",
            provider = known.name
        ));
    }
    if providers.read(cx).briefs_off_without(id) {
        description.push(' ');
        description.push_str(&text("settings.provider.remove.briefs"));
    }
    let description: SharedString = description.into();
    let (providers, id) = (providers.downgrade(), id.to_owned());
    open_alert_dialog(window, cx, move |_, _| {
        let (providers, id) = (providers.clone(), id.clone());
        AlertDialog::new(
            rust_i18n::t!("settings.provider.remove.title", provider = name).into_owned(),
            description.clone(),
            text("settings.remove.ok"),
            text("dialog.cancel"),
        )
        .destructive()
        .on_confirm(move |window, cx| {
            if let Ok(removed) = providers.update(cx, |providers, cx| providers.remove(&id, cx)) {
                told_later(removed, window, cx);
            }
        })
    });
}

/// How `known` looks, for what draws a mark.
pub(super) fn brand(known: &KnownProvider) -> gargouille_model::SourceIdentity {
    gargouille_model::SourceIdentity {
        id: known.id,
        name: known.name,
        mark: known.mark,
        color_light: known.color_light,
        color_dark: known.color_dark,
        reactions: &[],
    }
}

// Adding and editing a provider.

/// What the dialog is for.
enum Mode {
    /// A new provider.
    Add,
    /// Provider `id`, as listed: its URL, the forms recorded, whether it has a key.
    Edit {
        id: String,
        url: String,
        forms: Vec<ApiForm>,
        has_key: bool,
        /// The known provider its key was signed in for: its URL and key are the sign-in's, only
        /// its name is the user's.
        signed_in: Option<&'static KnownProvider>,
    },
}

/// What the dialog's test said of the provider as the form describes it.
enum Tested {
    Found(ProviderTest),
    Failed(SharedString),
}

/// The "add a provider" (or "edit") dialog's state. It holds the key only in its field: it is
/// never shown again once typed, nor printed.
struct ProviderForm {
    /// Its dialog, closed once it is saved, whatever is open by then.
    dialog: DialogHandle,
    providers: WeakEntity<ProvidersStore>,
    mode: Mode,
    /// The stored key is to be removed: the provider takes none.
    remove_key: bool,
    name: Entity<InputState>,
    url: Entity<InputState>,
    key: Entity<InputState>,
    name_error: Option<SharedString>,
    url_error: Option<SharedString>,
    key_error: Option<SharedString>,
    /// What went wrong saving.
    error: Option<SharedString>,
    tested: Option<Tested>,
    testing: Option<Task<()>>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

/// What a test or a save is asked with: the fields, checked.
struct Described {
    name: String,
    /// As stored: without `/v1`.
    url: String,
    /// The key typed, if any.
    key: Option<ApiKey>,
}

impl ProviderForm {
    /// The form changed: what a test said no longer holds.
    fn forget_test(&mut self, cx: &mut Context<Self>) {
        self.tested = None;
        self.testing = None;
        self.key_error = None;
        cx.notify();
    }

    /// The fields, checked (the name only when `named`); `None` with the reasons shown.
    fn described(&mut self, named: bool, cx: &mut Context<Self>) -> Option<Described> {
        let name = self.name.read(cx).value().trim().to_owned();
        let url = self.url.read(cx).value().trim().to_owned();
        let key = self.key.read(cx).value().trim().to_owned();
        self.name_error = (named && name.is_empty()).then(|| text("settings.provider.error.name"));
        let url = normalize_url(&url).map_err(|error| SharedString::from(error.to_string()));
        self.url_error = url.as_ref().err().cloned();
        self.key_error = None;
        self.error = None;
        cx.notify();
        let url = url.ok()?;
        // A new address never goes with the old address's key: it is typed again.
        if let Mode::Edit {
            url: stored,
            has_key: true,
            ..
        } = &self.mode
            && *stored != url
            && key.is_empty()
            && !self.remove_key
        {
            self.key_error = Some(text("settings.provider.error.key_again"));
            return None;
        }
        if self.name_error.is_some() {
            return None;
        }
        Some(Described {
            name,
            url,
            key: (!key.is_empty() && !self.remove_key).then(|| ApiKey::new(key)),
        })
    }

    /// The forms to record. At the stored address: what was recorded, as the test changed it (a
    /// form it could not ask stays as it was). Elsewhere: what the test found.
    fn forms(&self, url: &str) -> Vec<ApiForm> {
        let found = match &self.tested {
            Some(Tested::Found(test)) => Some(test),
            _ => None,
        };
        match (&self.mode, found) {
            (Mode::Edit { url: stored, forms, .. }, Some(test)) if stored == url => test.recorded(forms),
            (Mode::Edit { url: stored, forms, .. }, None) if stored == url => forms.clone(),
            (_, Some(test)) => test.forms(),
            (_, None) => Vec::new(),
        }
    }
}

/// Tests the provider `form` describes, as it is; nothing is written, unless it is a provider
/// already saved tested as it is (the engine then records the forms it found).
fn test(form: &Entity<ProviderForm>, window: &mut Window, cx: &mut App) {
    if form.read(cx).testing.is_some() || form.read(cx).saving {
        return;
    }
    let Some(described) = form.update(cx, |form, cx| form.described(false, cx)) else {
        window.refresh();
        return;
    };
    let state = form.read(cx);
    let call = state.providers.upgrade().and_then(|providers| {
        let providers = providers.read(cx);
        match &state.mode {
            Mode::Edit { id, url, .. } if *url == described.url && described.key.is_none() && !state.remove_key => {
                providers.test_saved(id)
            }
            _ => providers.test_new(described.url, described.key),
        }
    });
    let Some(call) = call else {
        form.update(cx, |form, cx| {
            form.tested = Some(Tested::Failed(text("settings.provider.test.no_engine")));
            cx.notify();
        });
        window.refresh();
        return;
    };
    let weak = form.downgrade();
    let task = window.spawn(cx, async move |cx| {
        let tested = match call.await {
            Ok(test) => Tested::Found(test),
            Err(error) => Tested::Failed(error.to_string().into()),
        };
        let _ = cx.update(|window, cx| {
            let _ = weak.update(cx, |form, cx| {
                form.testing = None;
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

/// Saves the provider `form` describes through the engine (its key to the keychain), then closes
/// the dialog; or says why not, the dialog staying open.
fn submit(form: &Entity<ProviderForm>, window: &mut Window, cx: &mut App) {
    if form.read(cx).saving {
        return;
    }
    let Some(described) = form.update(cx, |form, cx| form.described(true, cx)) else {
        window.refresh();
        return;
    };
    let state = form.read(cx);
    let forms = state.forms(&described.url);
    let test = match &state.tested {
        Some(Tested::Found(test)) => Some(test.clone()),
        _ => None,
    };
    let Described { name, url, key } = described;
    let edited = match &state.mode {
        Mode::Add => None,
        Mode::Edit { id, .. } => Some(id.clone()),
    };
    let remove_key = state.remove_key;
    let saving = state.providers.clone().update(cx, |providers, cx| match edited {
        None => providers.add(name, url, forms, key, test, cx),
        Some(id) => {
            let key = match key {
                Some(key) => KeyChange::Replace(key),
                None if remove_key => KeyChange::Remove,
                None => KeyChange::Keep,
            };
            providers.edit(NewProvider { id, name, url, forms }, key, test, cx)
        }
    });
    // Gone: Gargouille is closing.
    let Ok(saving) = saving else { return };
    form.update(cx, |form, cx| {
        form.saving = true;
        cx.notify();
    });
    window.refresh();
    let weak = form.downgrade();
    once(
        saving,
        move |saved, window, cx| {
            let error = saved.as_ref().err().cloned();
            let dialog = weak.update(cx, |form, cx| {
                form.saving = false;
                form.error = error;
                cx.notify();
                form.dialog.clone()
            });
            match dialog {
                Ok(dialog) if saved.is_ok() => dialog.close(window, cx),
                Ok(_) => window.refresh(),
                // Closed meanwhile: what went wrong is told all the same.
                Err(_) => {
                    told(saved, window, cx);
                }
            }
        },
        window,
        cx,
    );
}

/// Which field has the focus when the dialog opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The name, the first field.
    Name,
    /// The key: "Replace key…".
    Key,
}

/// Opens the "add a provider" dialog; once added, the provider is in `providers.toml` and its key
/// in the keychain.
pub fn add_provider(providers: &Entity<ProvidersStore>, window: &mut Window, cx: &mut App) {
    open_form(providers, Mode::Add, Focus::Name, window, cx);
}

/// Opens the dialog editing provider `id`, `focus` in it; its key stays unless another is typed.
pub fn edit_provider(providers: &Entity<ProvidersStore>, id: &str, focus: Focus, window: &mut Window, cx: &mut App) {
    let Some(provider) = providers.read(cx).get(id).cloned() else {
        return;
    };
    let mode = Mode::Edit {
        id: provider.provider.id.clone(),
        url: provider.provider.url.clone(),
        forms: provider.provider.forms.clone(),
        has_key: provider.has_key,
        signed_in: provider
            .provider
            .sign_in
            .as_deref()
            .and_then(KnownProvider::by_id)
            .filter(|_| provider.has_key),
    };
    open_form(providers, mode, focus, window, cx);
}

fn open_form(providers: &Entity<ProvidersStore>, mode: Mode, focus: Focus, window: &mut Window, cx: &mut App) {
    let existing = match &mode {
        Mode::Edit { id, .. } => providers
            .read(cx)
            .get(id)
            .map(|provider| provider.provider.name.clone()),
        Mode::Add => None,
    };
    let (stored_url, has_key) = match &mode {
        Mode::Edit { url, has_key, .. } => (url.clone(), *has_key),
        Mode::Add => (String::new(), false),
    };
    let name_value = existing.clone().unwrap_or_default();
    let name = cx.new(|cx| InputState::new(window, cx).default_value(name_value));
    let url = cx.new(|cx| InputState::new(window, cx).default_value(stored_url));
    let key = cx.new(|cx| {
        let key = InputState::new(window, cx).masked(true);
        if has_key {
            key.placeholder(text("settings.provider.key.unchanged"))
        } else {
            key
        }
    });
    let form = cx.new(|cx| {
        let forget =
            |form: &mut ProviderForm, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<ProviderForm>| {
                if matches!(event, InputEvent::Change) {
                    form.forget_test(cx);
                }
            };
        let subscriptions = vec![cx.subscribe(&url, forget), cx.subscribe(&key, forget)];
        ProviderForm {
            providers: providers.downgrade(),
            mode,
            remove_key: false,
            name: name.clone(),
            url,
            key: key.clone(),
            name_error: None,
            url_error: None,
            key_error: None,
            error: None,
            tested: None,
            testing: None,
            saving: false,
            dialog: DialogHandle::default(),
            _subscriptions: subscriptions,
        }
    });
    let editing = existing.is_some();
    let title: SharedString = match &existing {
        Some(name) => rust_i18n::t!("settings.provider.edit.title", provider = name)
            .into_owned()
            .into(),
        None => text("settings.provider.add.title"),
    };
    let opened = form.clone();
    let dialog = open_dialog(window, cx, move |_, cx| {
        let (body, save) = (form.clone(), form.clone());
        let saving = form.read(cx).saving;
        let dialog = Dialog::new(title.clone());
        let dialog = if editing {
            dialog
        } else {
            dialog.description(text("settings.provider.add.description"))
        };
        let action = match (editing, saving) {
            (_, true) => "settings.provider.saving",
            (true, false) => "settings.provider.edit.save",
            (false, false) => "settings.add.button",
        };
        dialog
            .body(move |_, cx| render_form(&body, cx))
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(text(action), true, move |_, window, cx| {
                submit(&save, window, cx);
                false
            })
    });
    opened.update(cx, |form, _| form.dialog = dialog);
    let focused = match focus {
        Focus::Name => name,
        Focus::Key => key,
    };
    let handle = focused.read(cx).focus_handle(cx);
    window.focus(&handle, cx);
}

/// One line of a test: an API form, and what it found.
fn tested_line(form: ApiForm, found: &FormTest, cx: &App) -> AnyElement {
    let (icon, color) = if found.speaks() {
        (IconName::CircleCheck, cx.colors().success)
    } else {
        (IconName::CircleX, cx.colors().muted_foreground)
    };
    div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .child(div().flex().text_color(color).child(icon))
        .child(
            Label::new(format!("{} · {}", form_name(form), form_said(found)))
                .id(format!("provider-test-{}", form.as_str()))
                .typography(Typography::Sm),
        )
        .into_any_element()
}

/// Testing the provider before saving it, and what the test found, form by form.
fn test_part(form: &Entity<ProviderForm>, state: &ProviderForm, cx: &App) -> AnyElement {
    let said: Vec<AnyElement> = match &state.tested {
        Some(Tested::Found(test)) => SHOWN_FORMS
            .into_iter()
            .map(|shown| tested_line(shown, test.form(shown), cx))
            .collect(),
        Some(Tested::Failed(error)) => vec![
            Label::new(error.clone())
                .id("provider-test-error")
                .typography(Typography::Sm)
                .text_color(cx.colors().danger)
                .into_any_element(),
        ],
        None => Vec::new(),
    };
    let form = form.clone();
    column()
        .gap(Space::Sm)
        .child(
            div().flex().child(
                Button::new("provider-test", text("settings.check"))
                    .size(ControlSize::Sm)
                    .loading(state.testing.is_some())
                    .on_click(move |_, window, cx| test(&form, window, cx)),
            ),
        )
        .children(said)
        .into_any_element()
}

/// The fields of a provider the user signed in to: its name. Its URL and its key are the
/// sign-in's.
fn signed_in_form(state: &ProviderForm, known: &KnownProvider, cx: &App) -> AnyElement {
    column()
        .gap(Space::Lg)
        .child(
            Field::new("provider-name-field", text("settings.provider.name"))
                .error(state.name_error.clone())
                .control(Input::new(
                    "provider-name-input",
                    &state.name,
                    text("settings.provider.name"),
                )),
        )
        .child(
            Label::secondary(rust_i18n::t!("settings.provider.signed_in.about", provider = known.name).into_owned())
                .id("provider-signed-in"),
        )
        .children(state.error.clone().map(|error| {
            Label::new(error)
                .id("provider-error")
                .typography(Typography::Sm)
                .text_color(cx.colors().danger)
        }))
        .into_any_element()
}

/// The dialog's fields.
fn render_form(form: &Entity<ProviderForm>, cx: &App) -> AnyElement {
    let state = form.read(cx);
    let has_key = matches!(state.mode, Mode::Edit { has_key: true, .. });
    if let Mode::Edit {
        signed_in: Some(known), ..
    } = &state.mode
    {
        return signed_in_form(state, known, cx);
    }
    column()
        .gap(Space::Lg)
        .child(
            Field::new("provider-name-field", text("settings.provider.name"))
                .error(state.name_error.clone())
                .control(Input::new(
                    "provider-name-input",
                    &state.name,
                    text("settings.provider.name"),
                )),
        )
        .child(
            Field::new("provider-url-field", text("settings.provider.url"))
                .error(state.url_error.clone())
                .control(Input::new(
                    "provider-url-input",
                    &state.url,
                    text("settings.provider.url"),
                )),
        )
        .child(
            Field::new("provider-key-field", text("settings.provider.key"))
                .description(text(if has_key {
                    "settings.provider.key.kept"
                } else {
                    "settings.provider.key.description"
                }))
                .error(state.key_error.clone())
                .control(Input::new(
                    "provider-key-input",
                    &state.key,
                    text("settings.provider.key"),
                )),
        )
        .when(has_key, |fields| {
            let form = form.clone();
            fields.child(
                Checkbox::new("provider-key-remove", text("settings.provider.key.remove"))
                    .checked(state.remove_key)
                    .on_change(move |remove, window, cx| {
                        form.update(cx, |form, cx| {
                            form.remove_key = *remove;
                            form.forget_test(cx);
                        });
                        window.refresh();
                    }),
            )
        })
        .child(test_part(form, state, cx))
        .children(state.error.clone().map(|error| {
            Label::new(error)
                .id("provider-error")
                .typography(Typography::Sm)
                .text_color(cx.colors().danger)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoint_is_its_address_without_the_scheme() {
        assert_eq!(endpoint("https://llm.example.com"), "llm.example.com");
        assert_eq!(endpoint("http://localhost:11434/"), "localhost:11434");
        assert_eq!(endpoint("https://openrouter.ai/api"), "openrouter.ai/api");
    }

    #[test]
    fn a_provider_speaking_no_form_says_the_most_telling_reason() {
        let test = ProviderTest {
            openai: FormTest::NotFound,
            anthropic: FormTest::KeyRefused { message: "no".into() },
        };
        assert_eq!(why_not(&test), "the key was refused");
        assert_eq!(models(1), "1 model");
        assert_eq!(models(31), "31 models");
    }

    #[test]
    fn a_known_providers_mark_never_takes_a_sources() {
        // Marks are kept by id, the sources' and the providers' together.
        let sources = [
            gargouille_github::IDENTITY.id,
            gargouille_gitlab::IDENTITY.id,
            gargouille_jira::IDENTITY.id,
        ];
        for known in gargouille_engine::KNOWN {
            assert!(!sources.contains(&known.id), "{}", known.id);
            assert_eq!(brand(known).id, known.id);
        }
    }
}
