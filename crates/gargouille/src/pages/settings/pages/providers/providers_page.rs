//! The AI providers' page: each provider, where it is, the API forms it speaks with how many
//! models the last test found, what uses it; adding one, and its row's menu. Under them, the
//! model of Gargouille's own calls (the briefs, the suggested actions, the next prompts), chosen
//! among the models the providers list.

use gargouille_engine::{ConfiguredProvider, KNOWN, KnownProvider};
use gargouille_ui::tokens::{ControlSize, Space, Width};
use gargouille_ui::{
    Button, ButtonVariant, DropdownMenu, Empty, Field, FoundState, IconName, Item, ItemGroup, ItemSize, Label, Menu,
    MenuItem, SourceMark,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use super::dialogs::{Focus, add_provider, confirm_remove_provider, edit_provider};
use super::model_select::ModelSelect;
use super::words::{SHOWN_FORMS, brand, endpoint, models, why_not};
use crate::pages::settings::components::{
    column, eid, form_name, form_section, frame, note, page, problem_line, surface,
};
use crate::pages::settings::setting::Setting;
use crate::parts::tell::told_later;
use crate::state::{AgentsStore, ProviderCheck, ProvidersStore, SignInState, SigningIn};
use crate::text;

/// What can be done to provider `id`, from its row's menu. One the user signed in to (`known`)
/// signs in again and has its key managed at its provider, where one with a typed key replaces
/// it.
fn provider_menu(
    providers: &Entity<ProvidersStore>,
    id: &str,
    signed_in: Option<&'static KnownProvider>,
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let (providers, id) = (providers.clone(), id.to_owned());
    move |_, _| {
        let test = {
            let (providers, id) = (providers.clone(), id.clone());
            MenuItem::new(text("settings.check")).on_click(move |_, _, cx| {
                providers.update(cx, |providers, cx| providers.check(&id, cx));
            })
        };
        let edit = {
            let (providers, id) = (providers.clone(), id.clone());
            MenuItem::new(text("settings.provider.edit.open"))
                .on_click(move |_, window, cx| edit_provider(&providers, &id, Focus::Name, window, cx))
        };
        let remove = {
            let (providers, id) = (providers.clone(), id.clone());
            MenuItem::new(text("settings.remove.open"))
                .destructive()
                .on_click(move |_, window, cx| confirm_remove_provider(&providers, &id, window, cx))
        };
        let menu = Menu::new().item(test).item(edit);
        let menu = if let Some(known) = signed_in {
            let again = {
                let providers = providers.clone();
                MenuItem::new(text("settings.provider.sign_in.again")).on_click(move |_, _, cx| {
                    providers.update(cx, |providers, cx| providers.sign_in(known, cx));
                })
            };
            let manage = {
                let (providers, id) = (providers.clone(), id.clone());
                MenuItem::new(rust_i18n::t!("settings.provider.key.manage", provider = known.name).into_owned())
                    .on_click(move |_, window, cx| {
                        let opened = providers.update(cx, |providers, cx| providers.manage_key(&id, cx));
                        told_later(opened, window, cx);
                    })
            };
            menu.item(again).item(manage)
        } else {
            let (providers, id) = (providers.clone(), id.clone());
            menu.item(
                MenuItem::new(text("settings.provider.key.replace"))
                    .on_click(move |_, window, cx| edit_provider(&providers, &id, Focus::Key, window, cx)),
            )
        };
        menu.separator().item(remove)
    }
}

/// Under the buttons: what signing in does, that the browser is away, or why the last sign-in
/// gave no key. Nothing when no provider is left to sign in to.
fn sign_in_line(providers: &ProvidersStore, offered: bool, cx: &App) -> Option<Label> {
    let said = |key: &str, known: &KnownProvider| -> SharedString {
        rust_i18n::t!(key, provider = known.name).into_owned().into()
    };
    match providers.signing_in() {
        Some(SigningIn {
            known,
            state: SignInState::Waiting { .. },
        }) => Some(note(
            "sign-in-waiting".into(),
            said("settings.provider.sign_in.waiting", known),
        )),
        Some(SigningIn {
            state: SignInState::Failed(error),
            ..
        }) => Some(problem_line(
            "sign-in-problem".into(),
            rust_i18n::t!("settings.provider.sign_in.failed", error = error)
                .into_owned()
                .into(),
            cx,
        )),
        None if offered => Some(note("sign-in-about".into(), text("settings.provider.sign_in.about"))),
        None => None,
    }
}

const MODEL: Setting = Setting::new(
    "brief-model-setting",
    "settings.providers.model",
    "settings.providers.model.words",
);

/// The page's settings: none without an engine to read the providers, or when it cannot. Those it
/// was not asked for yet are, once the page is shown.
pub(in crate::pages::settings) fn settings_of(providers: &ProvidersStore) -> Vec<Setting> {
    let known = providers.has_engine() && !matches!(providers.all(), Some(Err(_)));
    known.then_some(MODEL).into_iter().collect()
}

/// Why the briefs do not take the model of the select, when they do not: they are `off` in
/// `providers.toml`, or it gives them a model of their `own` (its provider's name, then its).
fn brief_override(off: bool, own: Option<(&str, &str)>) -> Option<SharedString> {
    if off {
        return Some(text("settings.providers.model.brief_off"));
    }
    let (provider, model) = own?;
    Some(
        rust_i18n::t!(
            "settings.providers.model.brief_own",
            model = format!("{provider} · {model}")
        )
        .into_owned()
        .into(),
    )
}

/// What uses provider `id`: the briefs, when their model is one of its; the agents reaching their
/// model through it.
fn users(providers: &ProvidersStore, agents: &AgentsStore, id: &str) -> Vec<String> {
    let briefs = providers
        .writes_briefs(id)
        .then(|| text("settings.provider.used.briefs").to_string());
    briefs
        .into_iter()
        .chain(agents.through(id).map(|agent| agent.name.clone()))
        .collect()
}

/// The page of the AI providers, and of the model of Gargouille's own calls.
pub(in crate::pages::settings) struct ProvidersPage {
    providers: Entity<ProvidersStore>,
    /// Those reaching their models through one: what uses it.
    agents: Entity<AgentsStore>,
    model: Entity<ModelSelect>,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: [Subscription; 3],
}

impl ProvidersPage {
    /// The page of `providers`, which `agents` reach their models through. They are listed and
    /// tested, once per engine. The setting `found` says is marked.
    pub(in crate::pages::settings) fn new(
        providers: Entity<ProvidersStore>,
        agents: Entity<AgentsStore>,
        found: Entity<FoundState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        providers.update(cx, ProvidersStore::list_once);
        let model = cx.new(|cx| ModelSelect::new(&providers, window, cx));
        Self {
            _changes: [
                cx.observe(&providers, |_, providers, cx| {
                    // Another engine has not listed them yet.
                    providers.update(cx, ProvidersStore::list_once);
                    cx.notify();
                }),
                cx.observe(&agents, |_, _, cx| cx.notify()),
                cx.observe(&model, |_, _, cx| cx.notify()),
            ],
            providers,
            agents,
            model,
            found,
        }
    }
}

impl Render for ProvidersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.providers.read(cx);
        if !store.has_engine() {
            return frame(Empty::new(
                "providers-no-engine",
                IconName::CircleAlert,
                text("settings.providers.no_engine"),
            ));
        }
        if let Some(Err(error)) = store.all() {
            return frame(
                Empty::new(
                    "providers-unreadable",
                    IconName::CircleAlert,
                    text("settings.providers.unreadable"),
                )
                .description(error.clone()),
            );
        }
        let own = store.briefs_own_model().map(|own| {
            let provider = store.get(&own.provider);
            // Its provider's id, when it is not listed.
            let name = provider.map_or(own.provider.as_str(), |provider| provider.provider.name.as_str());
            (name, own.model.as_str())
        });
        let overridden = brief_override(store.briefs_off(), own);
        frame(page(
            "providers-page",
            text("settings.section.providers"),
            &self.found,
            [
                providers_section(&self.providers, self.agents.read(cx), cx),
                own_calls_section(self.model.read(cx), overridden, &self.found),
            ],
        ))
    }
}

/// The AI providers, each with what its last test found and what uses it; adding one, or signing
/// in to one.
fn providers_section(providers: &Entity<ProvidersStore>, agents: &AgentsStore, cx: &App) -> AnyElement {
    let store = providers.read(cx);
    let list = match store.all() {
        Some(Ok(listed)) if listed.is_empty() => Label::secondary(text("settings.providers.none"))
            .id("providers-none")
            .into_any_element(),
        Some(Ok(listed)) => {
            let rows = listed.iter().fold(
                ItemGroup::new("providers", text("settings.section.providers")),
                |group, provider| group.item(provider_row(providers, agents, provider, cx)),
            );
            surface("providers", text("settings.section.providers"), rows, cx)
        }
        // One that cannot be read has a page of its own.
        None | Some(Err(_)) => Label::secondary(text("settings.providers.reading"))
            .id("providers-reading")
            .into_any_element(),
    };
    // A sign-in again from a row's menu shows where it stands here too.
    let offered = KNOWN
        .iter()
        .any(|known| known.sign_in.is_some() && store.signed_in(known).is_none());
    let add = providers.clone();
    column()
        .gap(Space::Md)
        .child(list)
        .child(
            div()
                .flex()
                .gap(Space::Sm)
                .child(
                    Button::new("add-provider", text("settings.provider.add.open"))
                        .leading_icon(IconName::Plus)
                        .on_click(move |_, window, cx| add_provider(&add, window, cx)),
                )
                .children(sign_in_buttons(providers, store)),
        )
        .children(sign_in_line(store, offered, cx))
        .into_any_element()
}

/// Gargouille's own calls: the model writing the briefs, the suggested actions and the next
/// prompts, chosen in `model`; none to choose without a provider. `overridden`: why the briefs do
/// not take it.
fn own_calls_section(model: &ModelSelect, overridden: Option<SharedString>, found: &Entity<FoundState>) -> AnyElement {
    let label = MODEL.title();
    let description = text("settings.providers.model.description");
    let description: SharedString = match overridden {
        Some(why) => format!("{description} {why}").into(),
        None => description,
    };
    let field = Field::new("brief-model-field", label.clone())
        .description(description)
        .control(model.select(label));
    form_section(
        "own-section",
        text("settings.providers.own"),
        column().w(Width::ListPane).child(MODEL.part(found, field)),
    )
}

/// A "Sign in with …" for each known provider that has a sign-in and no key from one yet,
/// each with its mark; while one is under way, giving it up.
fn sign_in_buttons(providers: &Entity<ProvidersStore>, store: &ProvidersStore) -> Vec<Button> {
    let waiting = match store.signing_in() {
        Some(SigningIn {
            known,
            state: SignInState::Waiting { .. },
        }) => Some(*known),
        _ => None,
    };
    let mut buttons: Vec<Button> = KNOWN
        .iter()
        .filter(|known| known.sign_in.is_some() && store.signed_in(known).is_none())
        .map(|known| {
            let providers = providers.clone();
            Button::new(
                eid("sign-in", known.id),
                rust_i18n::t!("settings.provider.sign_in", provider = known.name).into_owned(),
            )
            .leading(move || SourceMark::new(eid("sign-in-mark", known.id), brand(known)))
            .disabled(waiting.is_some())
            .loading(waiting == Some(known))
            .on_click(move |_, _, cx| providers.update(cx, |providers, cx| providers.sign_in(known, cx)))
        })
        .collect();
    // Giving the sign-in under way up, or putting away why the last one failed.
    let put_away = match store.signing_in().map(|signing_in| &signing_in.state) {
        Some(SignInState::Waiting { .. }) => Some(("sign-in-cancel", "dialog.cancel")),
        Some(SignInState::Failed(_)) => Some(("sign-in-dismiss", "settings.provider.sign_in.dismiss")),
        None => None,
    };
    if let Some((id, label)) = put_away {
        let providers = providers.clone();
        buttons.push(
            Button::new(id, text(label))
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, _, cx| providers.update(cx, ProvidersStore::cancel_sign_in)),
        );
    }
    buttons
}

/// One provider's row: its name; where it is, the forms it speaks with their models, whether
/// it takes a key, or why the last test found nothing; what uses it. A click edits it.
fn provider_row(
    providers: &Entity<ProvidersStore>,
    agents: &AgentsStore,
    configured: &ConfiguredProvider,
    cx: &App,
) -> Item {
    let store = providers.read(cx);
    let provider = &configured.provider;
    let id = provider.id.as_str();
    let check = store.check_of(id);
    let test = match check {
        Some(ProviderCheck::Tested(test)) => Some(test),
        _ => None,
    };
    let mut about = vec![endpoint(&provider.url)];
    for form in SHOWN_FORMS {
        match test.map(|test| test.form(form)) {
            Some(gargouille_engine::FormTest::Speaks { models: found }) => {
                about.push(format!("{}, {}", form_name(form), models(found.len())));
            }
            // What it is recorded as speaking, until a test says how many models.
            None if provider.forms.contains(&form) => about.push(form_name(form).to_string()),
            _ => {}
        }
    }
    // Its key is the sign-in's while the keychain holds it.
    let signed_in = provider
        .sign_in
        .as_deref()
        .and_then(KnownProvider::by_id)
        .filter(|_| configured.has_key);
    if signed_in.is_some() {
        about.push(text("settings.provider.signed_in").to_string());
    } else if !configured.has_key {
        about.push(text("settings.provider.no_key").to_string());
    }
    let item = Item::new(eid("provider", id)).size(ItemSize::Sm);
    // A provider known by name shows its mark, however its key came.
    let item = match KnownProvider::at(&provider.url) {
        Some(known) => item.media(SourceMark::new(eid("provider-mark", id), brand(known))),
        None => item.media(IconName::Server),
    };
    let item = item.title(provider.name.clone());
    let item = match check {
        Some(ProviderCheck::Tested(test)) if test.forms().is_empty() => {
            let line: SharedString = format!("{} · {}", endpoint(&provider.url), why_not(test)).into();
            item.description_element(problem_line(eid("provider-problem", id), line, cx))
        }
        Some(ProviderCheck::Failed(error)) => {
            item.description_element(problem_line(eid("provider-problem", id), error.clone(), cx))
        }
        Some(ProviderCheck::Testing) => {
            about.push(text("settings.provider.testing").to_string());
            item.description(about.join(" · "))
        }
        _ => item.description(about.join(" · ")),
    };
    let edit = {
        let (providers, id) = (providers.clone(), id.to_owned());
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            edit_provider(&providers, &id, Focus::Name, window, cx);
        }
    };
    let users = users(store, agents, id);
    let used: SharedString = if users.is_empty() {
        text("settings.provider.not_used")
    } else {
        users.join(", ").into()
    };
    item.on_click(edit)
        .context_menu(provider_menu(providers, id, signed_in))
        .action(note(eid("provider-used", id), used))
        // The menu's button keeps its click: the row's dialog stays closed.
        .action(DropdownMenu::new(
            Button::icon(
                eid("provider-more", id),
                IconName::Ellipsis,
                rust_i18n::t!("settings.provider.more", provider = provider.name).into_owned(),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm),
            provider_menu(providers, id, signed_in),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_briefs_say_why_they_do_not_take_the_model_chosen() {
        assert_eq!(brief_override(false, None), None);
        let own = brief_override(false, Some(("Acme", "large")));
        assert!(own.is_some_and(|why| why.contains("Acme · large")));
        let off = brief_override(true, Some(("Acme", "large")));
        assert!(
            off.is_some_and(|why| !why.contains("Acme")),
            "off, whatever their model"
        );
    }
}
