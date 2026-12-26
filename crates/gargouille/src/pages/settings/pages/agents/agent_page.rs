//! One agent's page: how it reaches its model, how it starts, what it is and supports, and what
//! can be done to it.

use std::collections::HashMap;

use gargouille_engine::{AgentConfig, ApiForm, FormTest, ProviderConfig, ProviderTest, agent_route};
use gargouille_model::agent::{AgentReport, CheckedAgent, ModelAccess, ProviderForm};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use gargouille_ui::{
    Button, ChoiceCard, DescriptionList, Empty, FoundState, IconName, Item, ItemGroup, ItemSize, Label,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, ElementId, Entity, SharedString, Subscription, Window, div};

use super::dialogs::confirm_remove_agent;
use super::start::{Start, StartEditor, start_section};
use super::words::{models_line, own_sign_in, program, prompts, sessions};
use crate::pages::settings::components::{column, eid, form_name, form_section, frame, page, problem_line, surface};
use crate::pages::settings::setting::Setting;
use crate::parts::tell::told;
use crate::state::{AgentCheck, AgentsStore, ProviderCheck, ProvidersStore};
use crate::text;

/// The page of one coding agent.
pub(in crate::pages::settings) struct AgentPage {
    id: String,
    agents: Entity<AgentsStore>,
    /// The AI providers it can be set to, as they were last known.
    providers: Providers,
    /// "How it starts", a row of it edited.
    start: Entity<StartEditor>,
    /// The setting a search found, marked in the page.
    found: Entity<FoundState>,
    _changes: [Subscription; 3],
}

/// How an agent reaches its model.
const ACCESS: Setting = Setting::new("agent-access", "settings.agent.access", "settings.agent.access.words");

/// The settings of the page of `agents`' agent `id`, in its order: how it reaches its model, unless
/// it cannot say (not installed, failing), then how it starts. An agent not asked yet is, once its
/// page is shown.
pub(in crate::pages::settings) fn settings_of(agents: &AgentsStore, id: &str) -> Vec<Setting> {
    let says = match agents.check_of(id) {
        Some(AgentCheck::Failed(_)) => false,
        Some(AgentCheck::Said(_) | AgentCheck::Checking) => true,
        None => agents.installed(id),
    };
    says.then_some(ACCESS)
        .into_iter()
        .chain(super::start::SETTINGS)
        .collect()
}

impl AgentPage {
    /// The page of `agents`' agent `id`, which can be set to one of the AI `providers`. It is asked
    /// what it is, and they are listed, once per engine. The setting `found` says is marked.
    pub(in crate::pages::settings) fn new(
        agents: Entity<AgentsStore>,
        providers: &Entity<ProvidersStore>,
        id: String,
        found: Entity<FoundState>,
        cx: &mut Context<Self>,
    ) -> Self {
        agents.update(cx, |agents, cx| agents.check_once(Some(&id), cx));
        providers.update(cx, ProvidersStore::list_once);
        let start = cx.new(|cx| StartEditor::new(agents.clone(), id.clone(), cx));
        Self {
            _changes: [
                cx.observe(&agents, |page, agents, cx| {
                    // Another engine knows nothing of it yet.
                    agents.update(cx, |agents, cx| agents.check_once(Some(&page.id), cx));
                    cx.notify();
                }),
                // They change for what this page does not show: a sign-in, the briefs' model.
                cx.observe(providers, |page, providers, cx| {
                    providers.update(cx, ProvidersStore::list_once);
                    let providers = Providers::known(providers.read(cx));
                    if page.providers != providers {
                        page.providers = providers;
                        cx.notify();
                    }
                }),
                cx.observe(&start, |_, _, cx| cx.notify()),
            ],
            id,
            agents,
            providers: Providers::known(providers.read(cx)),
            start,
            found,
        }
    }
}

impl Render for AgentPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.agents.read(cx);
        let Some(agent) = agents.get(&self.id) else {
            return frame(Empty::new("agent-gone", IconName::Bot, text("settings.agent.gone")));
        };
        let check = agents.check_of(&self.id);
        let access = match check {
            Some(AgentCheck::Said(checked)) => Some(Access::of(agent, checked, &self.providers)),
            _ => None,
        };
        let can = Can {
            check: agents.installed(&agent.id),
            make_default: !agents.is_default(&agent.id),
            remove: !agent.built_in,
        };
        let sections = access
            .map(|access| {
                let section = access_section(access, &agent.id, &self.agents, cx);
                ACCESS.part(&self.found, section).into_any_element()
            })
            .into_iter()
            .chain([
                start_section(&self.start, &Start::known(agents, agent, cx), &self.found, cx),
                about_section(check, can, &agent.id, &self.agents, cx),
            ]);
        frame(page("agent-page", agent.name.clone(), &self.found, sections))
    }
}

// How it reaches its model: what is shown.

/// The AI providers an agent can be set to.
#[derive(Debug, Default, PartialEq, Eq)]
struct Providers {
    /// `None`: not listed, or not yet.
    listed: Option<Vec<ProviderConfig>>,
    /// What each one's last test found, by provider.
    tests: HashMap<String, ProviderTest>,
}

impl Providers {
    /// Those `store` knows now.
    fn known(store: &ProvidersStore) -> Self {
        let listed: Option<Vec<ProviderConfig>> = match store.all() {
            Some(Ok(listed)) => Some(listed.iter().map(|listed| listed.provider.clone()).collect()),
            _ => None,
        };
        let tests = listed.iter().flatten().filter_map(|provider| {
            let ProviderCheck::Tested(test) = store.check_of(&provider.id)? else {
                return None;
            };
            Some((provider.id.clone(), test.clone()))
        });
        Self {
            tests: tests.collect(),
            listed,
        }
    }

    /// The models provider `id` listed in `form` when it was last tested.
    fn models(&self, id: &str, form: ApiForm) -> Option<&[String]> {
        match self.tests.get(id)?.form(form) {
            FormTest::Speaks { models } => Some(models),
            _ => None,
        }
    }
}

/// How an agent reaches its model, and what it can be set to instead.
#[derive(Debug, PartialEq, Eq)]
struct Access {
    ways: Ways,
    /// Why it cannot be set to a provider.
    why: Option<SharedString>,
    /// Why the provider it is set to does not answer.
    failure: Option<SharedString>,
}

/// The ways an agent can reach its model.
#[derive(Debug, PartialEq, Eq)]
enum Ways {
    /// Its own sign-in, described so: it takes no provider.
    OwnOnly(String),
    /// A choice between these.
    Choice(Vec<Way>),
}

/// A way for an agent to reach its model, in a choice.
#[derive(Debug, PartialEq, Eq)]
struct Way {
    /// The provider's id; `None`: the agent's own sign-in.
    provider: Option<String>,
    name: SharedString,
    about: Option<SharedString>,
    chosen: bool,
    /// The agent can be set to it now.
    offered: bool,
}

impl Access {
    /// How `agent`, which said `checked`, reaches its model: a choice between each provider of
    /// `providers` speaking a form it takes and its own sign-in; its own sign-in only when it takes
    /// none.
    fn of(agent: &AgentConfig, checked: &CheckedAgent, providers: &Providers) -> Self {
        let report = &checked.report;
        let failure = match &checked.access {
            ModelAccess::Provider(through) => through.failure.clone().map(SharedString::from),
            _ => None,
        };
        // A provider it lists with no form this version knows is none it can be set to; nor is an
        // empty list (`providers/list` failed, say).
        let takes = report.providers.as_ref().filter(|takes| {
            takes
                .iter()
                .flat_map(|listed| &listed.forms)
                .any(|form| !matches!(form, ProviderForm::Other(_)))
        });
        let Some(takes) = takes else {
            return Self {
                ways: Ways::without_choice(agent, report, providers),
                why: Some(no_provider(agent, report)),
                failure,
            };
        };
        let mut ways: Vec<Way> = providers
            .listed
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter_map(|provider| {
                let (_, form) = agent_route(takes, &provider.forms)?;
                Some(Way::through(provider, form, agent, checked, providers))
            })
            .collect();
        // Said once the providers are listed: none of them speaks a form the agent takes.
        let none = providers.listed.is_some() && ways.is_empty();
        let why = none.then(|| {
            let mut forms: Vec<&str> = Vec::new();
            for form in takes.iter().flat_map(|listed| &listed.forms) {
                if !forms.contains(&form.as_acp()) {
                    forms.push(form.as_acp());
                }
            }
            rust_i18n::t!(
                "settings.agent.no_compatible",
                agent = agent.name,
                forms = forms.join(", ")
            )
            .into_owned()
            .into()
        });
        ways.push(Way::own(agent, report));
        Self {
            ways: Ways::Choice(ways),
            why,
            failure,
        }
    }
}

impl Ways {
    /// Those of an agent that cannot be set to a provider now: its own sign-in. Still set to one
    /// (by hand, or before it went back to ACP 1), it is a choice: the provider, picked, and its
    /// own sign-in to go back to.
    fn without_choice(agent: &AgentConfig, report: &AgentReport, providers: &Providers) -> Self {
        let Some(chosen) = &agent.provider else {
            return Self::OwnOnly(own_sign_in(report, &agent.name));
        };
        let listed = providers
            .listed
            .iter()
            .flatten()
            .find(|provider| provider.id == *chosen);
        let name = listed.map_or(chosen, |provider| &provider.name).clone();
        Self::Choice(vec![
            Way {
                provider: Some(chosen.clone()),
                name: name.into(),
                about: None,
                chosen: true,
                offered: false,
            },
            Way::own(agent, report),
        ])
    }
}

impl Way {
    /// `agent`'s own sign-in: chosen when it has no provider.
    fn own(agent: &AgentConfig, report: &AgentReport) -> Self {
        Self {
            provider: None,
            name: text("settings.agent.own_sign_in"),
            about: Some(own_sign_in(report, &agent.name).into()),
            chosen: agent.provider.is_none(),
            offered: true,
        }
    }

    /// `provider`, reached in `form`, for `agent`, which said `checked`: with its models as it
    /// lists them (its last test in `providers`, or the agent's check).
    fn through(
        provider: &ProviderConfig,
        form: ApiForm,
        agent: &AgentConfig,
        checked: &CheckedAgent,
        providers: &Providers,
    ) -> Self {
        let models = providers.models(&provider.id, form).or(match &checked.access {
            ModelAccess::Provider(through) if through.provider == provider.id => Some(&through.models),
            _ => None,
        });
        let about = match models {
            Some(models) if !models.is_empty() => rust_i18n::t!(
                "settings.agent.provider.about",
                form = form_name(form),
                models = models_line(models)
            )
            .into_owned(),
            _ => form_name(form).to_string(),
        };
        Self {
            provider: Some(provider.id.clone()),
            name: provider.name.clone().into(),
            about: Some(about.into()),
            chosen: agent.provider.as_deref() == Some(provider.id.as_str()),
            offered: true,
        }
    }
}

/// Why `agent` cannot be set to a provider: it lists none it can be set to, or does not advertise
/// `providers`.
fn no_provider(agent: &AgentConfig, report: &AgentReport) -> SharedString {
    if report.providers.is_some() {
        rust_i18n::t!("settings.agent.no_provider_listed", agent = agent.name)
    } else {
        rust_i18n::t!("settings.agent.no_provider", agent = agent.name)
    }
    .into_owned()
    .into()
}

// Drawing it.

/// How agent `id` reaches its model; picking another way writes `agents.toml`.
fn access_section(access: Access, id: &str, agents: &Entity<AgentsStore>, cx: &App) -> AnyElement {
    let ways = match access.ways {
        Ways::OwnOnly(about) => {
            let only = ItemGroup::new("model-access", text("settings.agent.access")).item(
                Item::new("agent-own-sign-in")
                    .size(ItemSize::Sm)
                    .title(text("settings.agent.own_sign_in"))
                    .description(about),
            );
            surface("model-access", text("settings.agent.access"), only, cx)
        }
        Ways::Choice(ways) => column()
            .gap(Space::Sm)
            .children(ways.into_iter().map(|way| way_card(way, id, agents)))
            .into_any_element(),
    };
    form_section(
        "access-section",
        ACCESS.title(),
        column()
            .gap(Space::Sm)
            .child(ways)
            .children(access.why.map(|why| Label::secondary(why).id("agent-no-provider")))
            .children(
                access
                    .failure
                    .map(|failure| problem_line("agent-access-problem".into(), failure, cx)),
            ),
    )
}

/// The card of `way`, picked when it is agent `id`'s.
fn way_card(way: Way, id: &str, agents: &Entity<AgentsStore>) -> ChoiceCard {
    let card_id = way
        .provider
        .as_deref()
        .map_or(ElementId::from("access-own"), |provider| {
            eid("access-provider", provider)
        });
    let card = ChoiceCard::new(card_id, way.name).selected(way.chosen);
    let card = match way.about {
        Some(about) => card.description(about),
        None => card,
    };
    if !way.offered {
        return card;
    }
    let (agents, id, provider) = (agents.clone(), id.to_owned(), way.provider);
    card.on_click(move |window, cx| {
        let chosen = agents.update(cx, |agents, cx| agents.choose_provider(&id, provider.as_deref(), cx));
        told(chosen, window, cx);
    })
}

/// What can be done to an agent.
#[derive(Debug, Clone, Copy)]
struct Can {
    /// Its program found: not found, the command's row has its own Check again.
    check: bool,
    make_default: bool,
    /// The user added it.
    remove: bool,
}

/// What agent `id` is and supports, as `check` said, or what is wrong; then what can be done.
fn about_section(check: Option<&AgentCheck>, can: Can, id: &str, agents: &Entity<AgentsStore>, cx: &App) -> AnyElement {
    let facts = match check {
        Some(AgentCheck::Said(checked)) => Some(facts(&checked.report, cx)),
        _ => None,
    };
    let state = match check {
        // Not found: "How it starts" says so, with what to do.
        _ if !can.check => None,
        Some(AgentCheck::Failed(error)) => Some(problem_line("agent-problem".into(), error.clone(), cx)),
        Some(AgentCheck::Checking) => Some(Label::secondary(text("settings.agent.checking")).id("agent-checking")),
        _ => None,
    };
    let checking = matches!(check, Some(AgentCheck::Checking));
    form_section(
        "about-section",
        text("settings.agent.about"),
        column()
            .gap(Space::Md)
            .children(facts)
            .children(state)
            .child(actions(can, checking, id, agents)),
    )
}

/// What an agent is and what it supports, as it said when it was checked.
fn facts(report: &AgentReport, cx: &App) -> DescriptionList {
    let list = DescriptionList::new("agent-facts", text("settings.agent.facts")).columns(2);
    let list = match program(report) {
        Some(program) => list.entry(text("settings.agent.program"), fact("agent-program", program)),
        None => list,
    };
    let protocol = div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .child(fact(
            "agent-protocol",
            rust_i18n::t!("settings.agent.acp", version = report.protocol_version).into_owned(),
        ))
        .when(report.deprecated_protocol(), |protocol| {
            protocol.child(fact("agent-deprecated", text("settings.agent.deprecated")).text_color(cx.colors().warning))
        });
    list.entry(text("settings.agent.protocol"), protocol)
        .entry(
            text("settings.agent.prompts"),
            fact("agent-prompts", prompts(report.prompt)),
        )
        .entry(
            text("settings.agent.sessions"),
            fact("agent-sessions", sessions(report.sessions)),
        )
}

/// A fact's value, in the facts' step.
fn fact(id: &'static str, value: impl Into<SharedString>) -> Label {
    Label::new(value).id(id).typography(Typography::Sm)
}

/// Checking agent `id` again (`checking` while it is), making it the default, removing it.
fn actions(can: Can, checking: bool, id: &str, agents: &Entity<AgentsStore>) -> impl IntoElement {
    let check = can.check.then(|| {
        let (agents, id) = (agents.clone(), id.to_owned());
        Button::new("agent-check", text("settings.agent.check"))
            .size(ControlSize::Sm)
            .loading(checking)
            .on_click(move |_, _, cx| agents.update(cx, |agents, cx| agents.check(&id, cx)))
    });
    let make_default = can.make_default.then(|| {
        let (agents, id) = (agents.clone(), id.to_owned());
        Button::new("agent-make-default", text("settings.agent.make_default"))
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| {
                let made = agents.update(cx, |agents, cx| agents.make_default(&id, cx));
                told(made, window, cx);
            })
    });
    let remove = can.remove.then(|| {
        let (agents, id) = (agents.clone(), id.to_owned());
        Button::new("agent-remove", text("settings.agent.remove.open"))
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| confirm_remove_agent(&agents, &id, window, cx))
    });
    div()
        .flex()
        .gap(Space::Sm)
        .children(check)
        .children(make_default)
        .children(remove)
}

#[cfg(test)]
mod tests {
    use gargouille_engine::AgentsConfig;
    use gargouille_model::agent::{AgentProvider, ProviderAccess};

    use super::*;

    /// Agent "mine", set to `provider`.
    fn agent(provider: Option<&str>) -> AgentConfig {
        let provider = provider.map_or_default(|provider| format!("provider = \"{provider}\"\n"));
        let file =
            format!("version = 2\n[[agent]]\nid = \"mine\"\nname = \"Mine\"\ncommand = \"mine-acp\"\n{provider}");
        AgentsConfig::parse(&file).unwrap().agent("mine").unwrap().clone()
    }

    /// What it said: the forms it takes a provider in (`None`: it takes none), its access.
    fn checked(forms: Option<&[ProviderForm]>, access: ModelAccess) -> CheckedAgent {
        let taken = |forms: &[ProviderForm]| AgentProvider {
            id: "main".into(),
            forms: forms.to_vec(),
            required: false,
            current: None,
        };
        CheckedAgent {
            report: AgentReport {
                protocol_version: 2,
                providers: forms.map(|forms| vec![taken(forms)]),
                ..AgentReport::default()
            },
            access,
        }
    }

    /// Reached through provider "acme", which the agent's check listed `models` of.
    fn through_acme(models: &[&str], failure: Option<&str>) -> ModelAccess {
        ModelAccess::Provider(ProviderAccess {
            provider: "acme".into(),
            name: "Acme".into(),
            form: Some(ProviderForm::OpenAi),
            models: models.iter().map(|model| (*model).to_owned()).collect(),
            failure: failure.map(str::to_owned),
        })
    }

    /// "Acme", speaking `OpenAI`'s form, and "Other", Anthropic's.
    fn providers() -> Providers {
        let provider = |id: &str, name: &str, form| ProviderConfig {
            id: id.into(),
            name: name.into(),
            url: "https://llm.example.com".into(),
            forms: vec![form],
            sign_in: None,
        };
        Providers {
            listed: Some(vec![
                provider("acme", "Acme", ApiForm::OpenAi),
                provider("other", "Other", ApiForm::Anthropic),
            ]),
            tests: HashMap::new(),
        }
    }

    /// Each way of `access`: its provider, whether it is chosen, whether it is offered.
    fn ways(access: &Access) -> Vec<(Option<&str>, bool, bool)> {
        match &access.ways {
            Ways::OwnOnly(_) => Vec::new(),
            Ways::Choice(ways) => ways
                .iter()
                .map(|way| (way.provider.as_deref(), way.chosen, way.offered))
                .collect(),
        }
    }

    #[test]
    fn only_the_providers_speaking_a_form_the_agent_takes_are_offered_then_its_own_sign_in() {
        let checked = checked(Some(&[ProviderForm::OpenAi]), ModelAccess::Managed);
        let access = Access::of(&agent(None), &checked, &providers());
        assert_eq!(ways(&access), [(Some("acme"), false, true), (None, true, true)]);
        assert_eq!((access.why, access.failure), (None, None));
    }

    #[test]
    fn no_provider_it_can_use_is_said_once_they_are_listed() {
        let checked = checked(Some(&[ProviderForm::Azure]), ModelAccess::Managed);
        let before = Access::of(&agent(None), &checked, &Providers::default());
        assert_eq!(ways(&before), [(None, true, true)]);
        assert_eq!(before.why, None);
        let after = Access::of(&agent(None), &checked, &providers());
        assert!(after.why.is_some_and(|why| why.contains(ProviderForm::Azure.as_acp())));
    }

    #[test]
    fn an_agent_taking_no_provider_has_its_own_sign_in_only() {
        for forms in [None, Some(&[][..]), Some(&[ProviderForm::Other("_mine".into())][..])] {
            let access = Access::of(&agent(None), &checked(forms, ModelAccess::Managed), &providers());
            assert!(matches!(access.ways, Ways::OwnOnly(_)), "{forms:?}");
            assert!(access.why.is_some(), "{forms:?}");
        }
    }

    #[test]
    fn still_set_to_a_provider_it_no_longer_takes_it_can_go_back_to_its_own_sign_in() {
        let checked = checked(None, through_acme(&[], Some("it takes none")));
        let access = Access::of(&agent(Some("acme")), &checked, &providers());
        assert_eq!(ways(&access), [(Some("acme"), true, false), (None, false, true)]);
        assert_eq!(access.failure.as_deref(), Some("it takes none"));
        let Ways::Choice(ways) = access.ways else {
            panic!("a choice")
        };
        assert_eq!(ways[0].name, "Acme");
    }

    #[test]
    fn a_providers_models_are_its_last_tests_else_the_agents_checks() {
        let checked = checked(Some(&[ProviderForm::OpenAi]), through_acme(&["checked"], None));
        let about = |providers: &Providers| {
            let access = Access::of(&agent(Some("acme")), &checked, providers);
            let Ways::Choice(ways) = access.ways else {
                panic!("a choice")
            };
            ways[0].about.clone().unwrap().to_string()
        };
        let mut providers = providers();
        assert!(about(&providers).contains("checked"), "{}", about(&providers));
        let test = ProviderTest {
            openai: FormTest::Speaks {
                models: vec!["tested".into()],
            },
            anthropic: FormTest::NotFound,
        };
        providers.tests.insert("acme".into(), test);
        let about = about(&providers);
        assert!(about.contains("tested") && !about.contains("checked"), "{about}");
    }
}
