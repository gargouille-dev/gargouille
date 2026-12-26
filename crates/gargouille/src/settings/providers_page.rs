//! The AI providers' page: each provider, where it is, the API forms it speaks with how many
//! models the last test found, what uses it; adding one, and its row's menu. Under them, the
//! model of Gargouille's own calls (the briefs, the suggested actions, the next prompts), chosen
//! among the models the providers list.

use gargouille_engine::{ConfiguredProvider, KNOWN, KnownProvider};
use gargouille_ui::tokens::{ControlSize, Space, Width};
use gargouille_ui::{
    Button, ButtonVariant, DropdownMenu, Empty, Field, IconName, IndexPath, Item, ItemGroup, ItemSize, Label, Menu,
    MenuItem, SearchableListItem as _, SearchableVec, Select, SelectEvent, SelectState, SourceMark,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};

use super::Settings;
use super::components::{column, form_section, page, surface};
use super::components::{eid, note, problem_line};
use super::page::SettingsPageView;
use super::providers::{
    Focus, ModelOption, SHOWN_FORMS, add_provider, brand, confirm_remove_provider, edit_provider, endpoint, form_name,
    model_options, models, why_not,
};
use super::setting::Setting;
use crate::state::{AgentsStore, ProviderCheck, ProvidersStore, SignInState, SigningIn};
use crate::tell::told_later;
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

/// The select of the briefs' model, and the options it was last given.
pub(crate) struct ModelSelect {
    state: Entity<SelectState<SearchableVec<ModelOption>>>,
    options: Vec<ModelOption>,
    _confirm: Subscription,
    _follow: Subscription,
}

/// What the briefs' select offers as `providers` stand, and the row to show as chosen.
fn options_of(providers: &ProvidersStore) -> (Vec<ModelOption>, Option<IndexPath>) {
    let (options, chosen) = model_options(providers);
    let index = options
        .iter()
        .position(|option| *option.value() == chosen)
        .map(|row| IndexPath::default().row(row));
    (options, index)
}

impl ModelSelect {
    /// The select of the AI providers' page, made with its page: it follows `providers`
    /// (the models they list, the one chosen) as they change, and writes a choice through them.
    pub(super) fn new(
        providers: &Entity<ProvidersStore>,
        window: &mut Window,
        cx: &mut Context<SettingsPageView>,
    ) -> Self {
        let (options, index) = options_of(providers.read(cx));
        let state = cx.new(|cx| {
            SelectState::new(SearchableVec::new(options.clone()), index, window, cx)
                // A gateway lists hundreds of models.
                .searchable(true)
        });
        let store = providers.clone();
        let confirm = cx.subscribe_in(
            &state,
            window,
            move |_: &mut SettingsPageView, _, event: &SelectEvent<SearchableVec<ModelOption>>, window, cx| {
                let SelectEvent::Confirm(Some(choice)) = event else {
                    return;
                };
                let chosen = store.update(cx, |providers, cx| providers.choose_model(choice.clone(), cx));
                told_later(chosen, window, cx);
            },
        );
        let follow = cx.observe_in(
            providers,
            window,
            |view: &mut SettingsPageView, providers, window, cx| {
                if let Some(select) = &mut view.model_select {
                    select.follow(&providers, window, cx);
                }
            },
        );
        Self {
            state,
            options,
            _confirm: confirm,
            _follow: follow,
        }
    }

    /// Takes the options and the choice `providers` say now, when they changed.
    fn follow(&mut self, providers: &Entity<ProvidersStore>, window: &mut Window, cx: &mut App) {
        let (options, index) = options_of(providers.read(cx));
        let changed = self.options != options;
        // The choice confirmed, not the row the keyboard is on.
        let chosen = index.map(|index| options[index.row].value());
        let moved = self.state.read(cx).selected_value() != chosen;
        if !changed && !moved {
            return;
        }
        if changed {
            self.options.clone_from(&options);
        }
        self.state.update(cx, |state, cx| {
            if changed {
                state.set_items(SearchableVec::new(options), window, cx);
            }
            state.set_selected_index(index, window, cx);
        });
    }
}

const MODEL: Setting = Setting::new(
    "brief-model-setting",
    "settings.providers.model",
    "settings.providers.model.words",
);

/// The page's settings: none without an engine to read the providers, or when it cannot. Those it
/// was not asked for yet are, once the page is shown.
pub(super) fn settings_of(providers: &ProvidersStore) -> Vec<Setting> {
    let known = providers.has_engine() && !matches!(providers.all(), Some(Err(_)));
    known.then_some(MODEL).into_iter().collect()
}

/// Why the briefs do not take the model of the select, when they do not: a model of their own in
/// `providers.toml`, or theirs left out there.
fn brief_override(providers: &ProvidersStore) -> Option<SharedString> {
    if providers.briefs_off() {
        return Some(text("settings.providers.model.brief_off"));
    }
    let own = providers.briefs_own_model()?;
    let provider = providers
        .get(&own.provider)
        .map_or(own.provider.as_str(), |provider| provider.provider.name.as_str());
    Some(
        rust_i18n::t!(
            "settings.providers.model.brief_own",
            model = format!("{provider} · {}", own.model)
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

impl SettingsPageView {
    /// Gargouille's own calls: the model writing the briefs, the suggested actions and the next
    /// prompts; none to choose without a provider.
    fn own_calls(&self, cx: &App) -> Option<AnyElement> {
        let select = self.model_select.as_ref()?;
        let label = MODEL.title();
        let description = text("settings.providers.model.description");
        let description: SharedString = match brief_override(self.settings.read(cx).providers.read(cx)) {
            Some(why) => format!("{description} {why}").into(),
            None => description,
        };
        let field = Field::new("brief-model-field", label.clone())
            .description(description)
            .control(
                Select::new("brief-model-select", &select.state, label)
                    .placeholder(text("settings.providers.model.no_provider"))
                    .disabled(select.options.is_empty()),
            );
        Some(form_section(
            "own-section",
            text("settings.providers.own"),
            column().w(Width::ListPane).child(MODEL.part(&self.found, field)),
        ))
    }

    /// The AI providers, each with what its last test found; adding one.
    pub(super) fn providers(&self, settings: &Settings, cx: &App) -> AnyElement {
        let store = settings.providers.read(cx);
        if !store.has_engine() {
            return Empty::new(
                "providers-no-engine",
                IconName::CircleAlert,
                text("settings.providers.no_engine"),
            )
            .into_any_element();
        }
        let list = match store.all() {
            None => Label::secondary(text("settings.providers.reading"))
                .id("providers-reading")
                .into_any_element(),
            Some(Err(error)) => {
                return Empty::new(
                    "providers-unreadable",
                    IconName::CircleAlert,
                    text("settings.providers.unreadable"),
                )
                .description(error.clone())
                .into_any_element();
            }
            Some(Ok(providers)) if providers.is_empty() => Label::secondary(text("settings.providers.none"))
                .id("providers-none")
                .into_any_element(),
            Some(Ok(providers)) => {
                let rows = providers.iter().fold(
                    ItemGroup::new("providers", text("settings.section.providers")),
                    |group, provider| group.item(provider_row(settings, provider, cx)),
                );
                surface("providers", text("settings.section.providers"), rows, cx)
            }
        };
        let entity = settings.providers.clone();
        let sign_in = sign_in_buttons(&settings.providers, store);
        // A sign-in again from a row's menu shows where it stands here too.
        let offered = KNOWN
            .iter()
            .any(|known| known.sign_in.is_some() && store.signed_in(known).is_none());
        let providers = column()
            .gap(Space::Md)
            .child(list)
            .child(
                div()
                    .flex()
                    .gap(Space::Sm)
                    .child(
                        Button::new("add-provider", text("settings.provider.add.open"))
                            .leading_icon(IconName::Plus)
                            .on_click(move |_, window, cx| add_provider(&entity, window, cx)),
                    )
                    .children(sign_in),
            )
            .children(sign_in_line(store, offered, cx))
            .into_any_element();
        page(
            "providers-page",
            text("settings.section.providers"),
            &self.found,
            std::iter::once(providers).chain(self.own_calls(cx)),
        )
        .into_any_element()
    }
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
fn provider_row(settings: &Settings, configured: &ConfiguredProvider, cx: &App) -> Item {
    let provider = &configured.provider;
    let id = provider.id.as_str();
    let check = settings.providers.read(cx).check_of(id);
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
        let (providers, id) = (settings.providers.clone(), id.to_owned());
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            edit_provider(&providers, &id, Focus::Name, window, cx);
        }
    };
    let users = users(settings.providers.read(cx), settings.agents.read(cx), id);
    let used: SharedString = if users.is_empty() {
        text("settings.provider.not_used")
    } else {
        users.join(", ").into()
    };
    item.on_click(edit)
        .context_menu(provider_menu(&settings.providers, id, signed_in))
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
            provider_menu(&settings.providers, id, signed_in),
        ))
}
