//! The select of the model of Gargouille's own calls, among those the AI providers list.

use std::collections::HashSet;

use gargouille_engine::{ConfiguredProvider, FormTest, ModelChoice};
use gargouille_ui::{IndexPath, SearchableListItem, SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Window};

use super::words::SHOWN_FORMS;
use crate::parts::tell::told_later;
use crate::state::{ProviderCheck, ProvidersStore};
use crate::text;

/// A model the briefs' select offers: "Acme gateway · claude-b"; or none, "None".
#[derive(Debug, Clone, PartialEq, Eq)]
struct ModelOption {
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
/// first); the one `chosen` among them even when no test lists it. Also the option to show as chosen.
fn model_options<'a>(
    providers: &[ConfiguredProvider],
    check_of: impl Fn(&str) -> Option<&'a ProviderCheck>,
    chosen: Option<&ModelChoice>,
) -> (Vec<ModelOption>, Option<ModelChoice>) {
    if providers.is_empty() {
        // Nothing to choose from: the select says so.
        return (Vec::new(), None);
    }
    let mut options = vec![ModelOption {
        title: text("settings.providers.model.none"),
        choice: None,
    }];
    let mut shown = None;
    for configured in providers {
        let provider = &configured.provider;
        let mut listed: Vec<ModelChoice> = Vec::new();
        if let Some(ProviderCheck::Tested(test)) = check_of(&provider.id) {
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

/// What the select offers as `providers` stand, and the row to show as chosen.
fn options_of(providers: &ProvidersStore) -> (Vec<ModelOption>, Option<IndexPath>) {
    let listed = match providers.all() {
        Some(Ok(listed)) => listed.as_slice(),
        _ => &[],
    };
    let (options, chosen) = model_options(listed, |id| providers.check_of(id), providers.own_model());
    let index = options
        .iter()
        .position(|option| *option.value() == chosen)
        .map(|row| IndexPath::default().row(row));
    (options, index)
}

/// The select, and the options it was last given: it follows the providers (the models they list,
/// the one chosen) as they change, and writes a choice through them.
pub(super) struct ModelSelect {
    state: Entity<SelectState<SearchableVec<ModelOption>>>,
    options: Vec<ModelOption>,
    _changes: [Subscription; 2],
}

impl ModelSelect {
    pub(super) fn new(providers: &Entity<ProvidersStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            move |_, _, event: &SelectEvent<SearchableVec<ModelOption>>, window, cx| {
                let SelectEvent::Confirm(Some(choice)) = event else {
                    return;
                };
                let chosen = store.update(cx, |providers, cx| providers.choose_model(choice.clone(), cx));
                told_later(chosen, window, cx);
            },
        );
        let follow = cx.observe_in(providers, window, |select, providers, window, cx| {
            select.follow(&providers, window, cx);
        });
        Self {
            state,
            options,
            _changes: [confirm, follow],
        }
    }

    /// Takes the options and the choice `providers` say now, when they changed.
    fn follow(&mut self, providers: &Entity<ProvidersStore>, window: &mut Window, cx: &mut Context<Self>) {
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
            // Whether there is one to choose may have changed.
            cx.notify();
        }
        self.state.update(cx, |state, cx| {
            if changed {
                state.set_items(SearchableVec::new(options), window, cx);
            }
            state.set_selected_index(index, window, cx);
        });
    }

    /// Whether there is no model to choose.
    fn is_empty(&self) -> bool {
        self.options.is_empty()
    }

    /// The select, called `label`.
    pub(super) fn select(&self, label: SharedString) -> impl IntoElement + use<> {
        Select::new("brief-model-select", &self.state, label)
            .placeholder(text("settings.providers.model.no_provider"))
            .disabled(self.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use gargouille_engine::{ProviderConfig, ProviderTest};

    use super::*;

    fn provider(id: &str, name: &str) -> ConfiguredProvider {
        ConfiguredProvider {
            provider: ProviderConfig {
                id: id.into(),
                name: name.into(),
                url: "https://llm.example.com".into(),
                forms: Vec::new(),
                sign_in: None,
            },
            has_key: true,
        }
    }

    fn model(provider: &str, model: &str) -> ModelChoice {
        ModelChoice {
            provider: provider.into(),
            model: model.into(),
            form: None,
            // As the user wrote it by hand.
            max_tokens: Some(1000),
        }
    }

    /// A test that found the models `both` in the two forms, and `openai` in `OpenAI`'s only.
    fn tested(both: &str, openai: &str) -> ProviderCheck {
        ProviderCheck::Tested(ProviderTest {
            openai: FormTest::Speaks {
                models: vec![both.into(), openai.into()],
            },
            anthropic: FormTest::Speaks {
                models: vec![both.into()],
            },
        })
    }

    fn titles(options: &[ModelOption]) -> Vec<&str> {
        options.iter().map(|option| option.title.as_ref()).collect()
    }

    #[test]
    fn a_model_listed_in_two_forms_is_offered_once_after_none() {
        let check = tested("large", "small");
        let (options, shown) = model_options(&[provider("acme", "Acme")], |_| Some(&check), None);
        assert_eq!(titles(&options), ["None", "Acme · large", "Acme · small"]);
        assert_eq!(shown, None);
    }

    #[test]
    fn the_model_chosen_is_offered_even_when_no_test_lists_it() {
        let chosen = model("acme", "retired");
        let providers = [provider("acme", "Acme"), provider("other", "Other")];
        // Not tested yet, then tested without it.
        let (options, shown) = model_options(&providers, |_| None, Some(&chosen));
        assert_eq!(titles(&options), ["None", "Acme · retired"]);
        assert_eq!(shown.as_ref(), Some(&chosen));
        let check = tested("large", "small");
        let of_acme = |id: &str| (id == "acme").then_some(&check);
        let (options, shown) = model_options(&providers, of_acme, Some(&chosen));
        assert_eq!(
            titles(&options),
            ["None", "Acme · large", "Acme · small", "Acme · retired"]
        );
        assert_eq!(shown.as_ref(), Some(&chosen));
    }

    #[test]
    fn the_model_chosen_is_offered_as_it_is_written() {
        let chosen = model("acme", "large");
        let check = tested("large", "small");
        let (options, _) = model_options(&[provider("acme", "Acme")], |_| Some(&check), Some(&chosen));
        assert_eq!(options.len(), 3, "once");
        assert_eq!(options[1].value(), &Some(chosen), "choosing it again writes nothing");
    }

    #[test]
    fn a_model_of_a_provider_that_is_gone_is_not_shown_and_without_a_provider_nothing_is() {
        let chosen = model("gone", "large");
        let (options, shown) = model_options(&[provider("acme", "Acme")], |_| None, Some(&chosen));
        assert_eq!((titles(&options), shown), (vec!["None"], None));
        assert_eq!(model_options(&[], |_| None, Some(&chosen)), (Vec::new(), None));
    }
}
