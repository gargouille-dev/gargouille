//! What is said of an agent, from what it said about itself when it was started.

use gargouille_model::agent::{
    Account, AgentReport, CheckedAgent, ModelAccess, PromptSupport, SessionSupport, SignInState,
};

use crate::text;

/// `items` in a sentence: `a`, `a or b`, `a, b or c`.
fn either(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => {
            rust_i18n::t!("settings.agent.either", first = first.join(", "), last = last).into_owned()
        }
    }
}

/// Who an account is, for display: its e-mail address or name, and its label.
fn account(account: &Account) -> String {
    let who = account.email.as_ref().or(account.name.as_ref());
    who.map_or_else(|| account.label.clone(), |who| format!("{who}, {}", account.label))
}

/// The models a provider lists, in a few words: `a, b, c`, `a, b, c and 4 more`.
pub(super) fn models_line(models: &[String]) -> String {
    const SHOWN: usize = 3;
    let shown = models
        .iter()
        .take(SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if models.len() > SHOWN {
        rust_i18n::t!(
            "settings.agent.models.more",
            models = shown,
            count = models.len() - SHOWN
        )
        .into_owned()
    } else {
        shown
    }
}

/// How the agent called `name` reaches its model, in a few words: through a provider and its
/// models, its own sign-in and its state or accounts, or managed by it.
pub(super) fn model_access(checked: &CheckedAgent, name: &str) -> String {
    let report = &checked.report;
    match &checked.access {
        ModelAccess::Provider(through) if through.models.is_empty() => {
            rust_i18n::t!("settings.agent.access.through", provider = through.name).into_owned()
        }
        ModelAccess::Provider(through) => rust_i18n::t!(
            "settings.agent.access.through_models",
            provider = through.name,
            models = models_line(&through.models)
        )
        .into_owned(),
        ModelAccess::SignIn(status) => {
            // The state decides: an account listed may have expired.
            let state = match status.state {
                SignInState::Authenticated if !status.accounts.is_empty() => {
                    Some(status.accounts.iter().map(account).collect::<Vec<_>>().join("; "))
                }
                SignInState::Authenticated => Some(text("settings.agent.access.signed_in").to_string()),
                SignInState::Unauthenticated => Some(text("settings.agent.access.not_signed_in").to_string()),
                SignInState::NotRequired => Some(text("settings.agent.access.not_required").to_string()),
                SignInState::Unknown => None,
            };
            let own = text("settings.agent.own_sign_in").to_string();
            state.map_or(own.clone(), |state| format!("{own} · {state}"))
        }
        ModelAccess::Managed if report.sign_in.is_empty() => {
            rust_i18n::t!("settings.agent.access.managed", agent = name).into_owned()
        }
        ModelAccess::Managed => {
            let methods: Vec<&str> = report.sign_in.iter().map(|method| method.name.as_str()).collect();
            rust_i18n::t!("settings.agent.access.own", methods = methods.join(", ")).into_owned()
        }
    }
}

/// What the agent called `name` says of its own sign-in: its state and accounts, and how it signs
/// in; or that it manages it, when it says nothing.
pub(super) fn own_sign_in(report: &AgentReport, name: &str) -> String {
    let state = report.sign_in_status.as_ref().and_then(|status| {
        let accounts: Vec<String> = status.accounts.iter().map(account).collect();
        // The state decides: an account listed may have expired.
        match status.state {
            SignInState::Authenticated if !accounts.is_empty() => {
                Some(rust_i18n::t!("settings.agent.own.signed_in_as", accounts = accounts.join("; ")).into_owned())
            }
            SignInState::Authenticated => Some(text("settings.agent.own.signed_in").to_string()),
            SignInState::Unauthenticated => Some(text("settings.agent.own.not_signed_in").to_string()),
            SignInState::NotRequired => Some(text("settings.agent.own.not_required").to_string()),
            SignInState::Unknown => None,
        }
    });
    let methods: Vec<&str> = report.sign_in.iter().map(|method| method.name.as_str()).collect();
    let how = (!methods.is_empty())
        .then(|| rust_i18n::t!("settings.agent.own.methods", agent = name, methods = either(&methods)).into_owned());
    let said: Vec<String> = state.into_iter().chain(how).collect();
    if said.is_empty() {
        rust_i18n::t!("settings.agent.own_sign_in.description", agent = name).into_owned()
    } else {
        said.join(" ")
    }
}

/// Its program and version, as it said: `claude-agent-acp 0.114.0`.
pub(super) fn program(report: &AgentReport) -> Option<String> {
    report
        .info
        .as_ref()
        .map(|info| format!("{} {}", info.name, info.version))
}

/// What the Agents' row of agent `name` says of it: how it reaches its model, an ACP 1
/// deprecated.
pub(super) fn agent_about(checked: &CheckedAgent, name: &str) -> String {
    let mut parts = vec![model_access(checked, name)];
    if checked.report.deprecated_protocol() {
        parts.push(text("settings.agent.acp1").to_string());
    }
    parts.join(" · ")
}

/// Capitalises the first letter of `line`.
fn sentence(line: &str) -> String {
    let mut chars = line.chars();
    chars
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// What a prompt may hold: `Text, images, embedded files`.
pub(super) fn prompts(support: PromptSupport) -> String {
    let mut parts = vec![text("settings.agent.prompt.text").to_string()];
    for (has, key) in [
        (support.image, "settings.agent.prompt.image"),
        (support.audio, "settings.agent.prompt.audio"),
        (support.embedded_context, "settings.agent.prompt.embedded"),
    ] {
        if has {
            parts.push(text(key).to_string());
        }
    }
    parts.join(", ")
}

/// What it does with sessions beyond opening them: `Resume, list, close`.
pub(super) fn sessions(support: SessionSupport) -> String {
    let parts: Vec<String> = [
        (support.load, "settings.agent.session.load"),
        (support.resume, "settings.agent.session.resume"),
        (support.list, "settings.agent.session.list"),
        (support.close, "settings.agent.session.close"),
        (support.delete, "settings.agent.session.delete"),
        (support.system_prompt, "settings.agent.session.system_prompt"),
        (support.additional_directories, "settings.agent.session.directories"),
    ]
    .into_iter()
    .filter(|(has, _)| *has)
    .map(|(_, key)| text(key).to_string())
    .collect();
    if parts.is_empty() {
        text("settings.agent.session.none").to_string()
    } else {
        sentence(&parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use gargouille_model::agent::{AgentInfo, ProviderAccess, ProviderForm, SignInKind, SignInMethod, SignInStatus};

    use super::*;

    fn method(id: &str, kind: SignInKind, description: Option<&str>) -> SignInMethod {
        SignInMethod {
            id: id.into(),
            name: format!("{id} login"),
            description: description.map(str::to_owned),
            kind,
        }
    }

    fn report(protocol_version: u16, sign_in: Vec<SignInMethod>) -> AgentReport {
        AgentReport {
            info: Some(AgentInfo {
                name: "mine-acp".into(),
                title: None,
                version: "1.2.3".into(),
            }),
            protocol_version,
            sign_in,
            ..AgentReport::default()
        }
    }

    fn checked(report: AgentReport, access: ModelAccess) -> CheckedAgent {
        CheckedAgent { report, access }
    }

    fn status(state: SignInState, accounts: Vec<Account>) -> SignInStatus {
        SignInStatus { state, accounts }
    }

    fn chatgpt() -> Account {
        Account {
            label: "ChatGPT".into(),
            description: None,
            name: None,
            email: Some("ada@acme.example".into()),
            organisation: None,
            active: Some(true),
        }
    }

    #[test]
    fn an_agents_row_says_how_it_reaches_its_model_and_an_old_protocol() {
        assert_eq!(
            agent_about(&checked(report(2, Vec::new()), ModelAccess::Managed), "Mine"),
            "Sign-in managed by Mine"
        );
        let methods = vec![
            method("a", SignInKind::Agent, None),
            method("b", SignInKind::Other, None),
        ];
        assert_eq!(
            agent_about(&checked(report(1, methods), ModelAccess::Managed), "Mine"),
            "Its own sign-in: a login, b login · ACP 1, deprecated"
        );
        let through = |models: Vec<String>, failure: Option<String>| {
            ModelAccess::Provider(ProviderAccess {
                provider: "acme".into(),
                name: "Acme LiteLLM".into(),
                form: Some(ProviderForm::Anthropic),
                models,
                failure,
            })
        };
        let models = ["opus", "sonnet", "haiku", "fable", "other"].map(String::from).to_vec();
        assert_eq!(
            agent_about(&checked(report(2, Vec::new()), through(models, None)), "Mine"),
            "Through Acme LiteLLM · opus, sonnet, haiku and 2 more"
        );
        assert_eq!(
            agent_about(&checked(report(2, Vec::new()), through(Vec::new(), None)), "Mine"),
            "Through Acme LiteLLM"
        );
        let signed = ModelAccess::SignIn(status(SignInState::Authenticated, vec![chatgpt()]));
        assert_eq!(
            agent_about(&checked(report(2, Vec::new()), signed), "Codex"),
            "Its own sign-in · ada@acme.example, ChatGPT"
        );
        let expired = ModelAccess::SignIn(status(SignInState::Unauthenticated, vec![chatgpt()]));
        assert_eq!(
            agent_about(&checked(report(2, Vec::new()), expired), "Codex"),
            "Its own sign-in · not signed in",
            "the state decides, not the accounts listed"
        );
        let not_signed = ModelAccess::SignIn(status(SignInState::Unauthenticated, Vec::new()));
        assert_eq!(
            agent_about(&checked(report(2, Vec::new()), not_signed), "Claude"),
            "Its own sign-in · not signed in"
        );
    }

    #[test]
    fn its_own_sign_in_says_its_state_and_how_it_signs_in() {
        let mut claude = report(
            2,
            vec![
                method("subscription", SignInKind::Agent, None),
                method("console", SignInKind::Agent, None),
            ],
        );
        claude.sign_in_status = Some(status(SignInState::Unauthenticated, Vec::new()));
        assert_eq!(
            own_sign_in(&claude, "Claude"),
            "Not signed in. Claude signs in with subscription login or console login."
        );
        let mut codex = report(2, Vec::new());
        codex.sign_in_status = Some(status(SignInState::Authenticated, vec![chatgpt()]));
        assert_eq!(own_sign_in(&codex, "Codex"), "Signed in as ada@acme.example, ChatGPT.");
        codex.sign_in_status = Some(status(SignInState::Unauthenticated, vec![chatgpt()]));
        assert_eq!(
            own_sign_in(&codex, "Codex"),
            "Not signed in.",
            "an account listed, expired: the state decides"
        );
        assert_eq!(
            own_sign_in(&report(1, Vec::new()), "OpenCode"),
            "Managed by OpenCode: its providers and logins are set up in OpenCode."
        );
    }

    #[test]
    fn what_an_agent_supports_is_said_in_a_few_words() {
        assert_eq!(prompts(PromptSupport::default()), "Text");
        assert_eq!(
            prompts(PromptSupport {
                image: true,
                audio: false,
                embedded_context: true
            }),
            "Text, images, embedded files"
        );
        assert_eq!(sessions(SessionSupport::default()), "New sessions only");
        assert_eq!(
            sessions(SessionSupport {
                load: true,
                ..SessionSupport::default()
            }),
            "Load"
        );
        assert_eq!(
            sessions(SessionSupport {
                resume: true,
                list: true,
                close: true,
                system_prompt: true,
                ..SessionSupport::default()
            }),
            "Resume, list, close, system prompt"
        );
    }
}
