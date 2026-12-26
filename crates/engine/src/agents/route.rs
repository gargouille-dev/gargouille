//! An agent's provider: the one of `providers.toml` its entry in `agents.toml` names, set on the
//! agent each time it starts (ACP `providers/set`, after `initialize`, before any session: the
//! agent keeps it for its process only). An agent naming none reaches its model by its own
//! sign-in, the default.
//!
//! The agent's provider set is the first it lists, in its order, taking one of the forms the
//! provider was recorded speaking, in the agent's order of forms. The base URL is the form's
//! convention: Anthropic's without `/v1` (the agent adds `/v1/messages`, `/v1/models`, as
//! claude-agent-acp does), OpenAI's with it (the agent adds `/models`, `/chat/completions`… as
//! codex-acp does); `providers.toml` keeps the URL without it ([`gargouille_llm::normalize_url`]).
//! The key, from the keychain, goes in the form's header: `x-api-key` for Anthropic's,
//! `Authorization: Bearer` for OpenAI's; a provider without a key sends none.
//!
//! A provider that cannot be set (not in `providers.toml`, an agent not letting Gargouille set
//! one, no form in common, the agent refusing it, or not answering within [`SET_TIMEOUT`]) stops
//! the session, saying why: never a silent fallback to the agent's own sign-in, which would send
//! the user's work through another account than the one chosen.

use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use gargouille_agent::Connection;
use gargouille_llm::{ApiForm, ApiKey, ProviderConfig};
use gargouille_model::agent::{
    AgentProvider, AgentReport, HeaderValue, ModelAccess, ProviderAccess, ProviderForm, ProviderSetting,
};

use super::{AgentConfig, AgentsConfig};
use crate::providers::UsedBy;
use crate::{Error, Result, Shared};

/// How long an agent may take to answer `providers/set` (it lists the provider's models
/// meanwhile: claude-agent-acp gives up after 10 s).
#[cfg(not(test))]
pub(crate) const SET_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(test)]
pub(crate) const SET_TIMEOUT: Duration = Duration::from_secs(3);

/// The provider an agent is set to, as resolved before it is set.
struct Resolved {
    provider: ProviderConfig,
    key: Option<ApiKey>,
    setting: ProviderSetting,
}

/// The form ACP names as `form`, of Gargouille's.
fn acp_form(form: ApiForm) -> ProviderForm {
    match form {
        ApiForm::OpenAi => ProviderForm::OpenAi,
        ApiForm::Anthropic => ProviderForm::Anthropic,
    }
}

fn api_form(form: &ProviderForm) -> Option<ApiForm> {
    match form {
        ProviderForm::OpenAi => Some(ApiForm::OpenAi),
        ProviderForm::Anthropic => Some(ApiForm::Anthropic),
        _ => None,
    }
}

/// `url` (stored without `/v1`) as `form`'s base URL.
fn base_url(url: &str, form: ApiForm) -> String {
    match form {
        ApiForm::Anthropic => url.to_owned(),
        ApiForm::OpenAi => format!("{url}/v1"),
    }
}

/// `key` in `form`'s header.
fn headers(form: ApiForm, key: Option<&ApiKey>) -> Vec<(String, HeaderValue)> {
    let Some(key) = key else { return Vec::new() };
    match form {
        ApiForm::Anthropic => vec![("x-api-key".to_owned(), HeaderValue::new(key.expose()))],
        ApiForm::OpenAi => vec![(
            "Authorization".to_owned(),
            HeaderValue::new(format!("Bearer {}", key.expose())),
        )],
    }
}

fn unusable(agent: &AgentConfig, provider: &str, why: impl Into<String>) -> Error {
    Error::ProviderUnusable {
        agent: agent.name.clone(),
        provider: provider.to_owned(),
        why: why.into(),
    }
}

/// What `agent` (which said `report`) is to be set to: `None` for its own sign-in.
async fn resolve(shared: &Shared, agent: &AgentConfig, report: &AgentReport) -> Result<Option<Resolved>> {
    let Some(id) = &agent.provider else { return Ok(None) };
    let (provider, key) = shared
        .providers
        .configured(id)
        .await?
        .ok_or_else(|| unusable(agent, id, "it is not in providers.toml"))?;
    // As when Gargouille reaches it itself: a key goes over HTTPS, or to this machine.
    if key.is_some() && !gargouille_source::http::key_may_go_to(&provider.url) {
        return Err(unusable(
            agent,
            id,
            format!(
                "{} is not HTTPS: a key is only sent over HTTPS, or to this machine",
                provider.url
            ),
        ));
    }
    let Some(offered) = &report.providers else {
        let v1 = if report.deprecated_protocol() {
            ": it speaks ACP v1, deprecated"
        } else {
            ""
        };
        return Err(unusable(
            agent,
            id,
            format!(
                "{} does not let Gargouille set its provider (ACP `providers`){v1}",
                agent.name
            ),
        ));
    };
    let Some((agent_provider, form)) = agent_route(offered, &provider.forms) else {
        let forms: Vec<&str> = provider.forms.iter().map(|form| form.as_str()).collect();
        let forms = if forms.is_empty() {
            "none recorded: test the provider".to_owned()
        } else {
            forms.join(", ")
        };
        return Err(unusable(
            agent,
            id,
            format!(
                "{} takes none of the API forms {} speaks ({forms})",
                agent.name, provider.name
            ),
        ));
    };
    let setting = ProviderSetting {
        provider: agent_provider,
        form: acp_form(form),
        base_url: base_url(&provider.url, form),
        headers: headers(form, key.as_ref()),
    };
    Ok(Some(Resolved { provider, key, setting }))
}

/// Which of an agent's providers (`offered`, as it listed them) a provider of Gargouille's
/// speaking `forms` is set on, and in which form: the first the agent lists taking one of them,
/// in the agent's order of forms. `None`: they have no form in common, and the provider cannot be
/// chosen for the agent.
#[must_use]
pub fn agent_route(offered: &[AgentProvider], forms: &[ApiForm]) -> Option<(String, ApiForm)> {
    let speaks: Vec<ProviderForm> = forms.iter().copied().map(acp_form).collect();
    offered.iter().find_map(|listed| {
        let form = listed.forms.iter().find(|form| speaks.contains(form))?;
        Some((listed.id.clone(), api_form(form)?))
    })
}

/// Sets `resolved` on `connection`, within [`SET_TIMEOUT`].
async fn set(agent: &AgentConfig, connection: &Connection, resolved: &Resolved) -> Result<()> {
    match tokio::time::timeout(SET_TIMEOUT, connection.set_provider(&resolved.setting)).await {
        Ok(set) => Ok(set?),
        Err(_) => Err(unusable(
            agent,
            &resolved.provider.id,
            format!(
                "{} did not answer `providers/set` within {} s",
                agent.name,
                SET_TIMEOUT.as_secs()
            ),
        )),
    }
}

/// Sets agent `agent`'s provider on `connection`, just started, when it has one: before any
/// session. A failure says why; the caller stops the agent.
pub(super) async fn apply(shared: &Shared, config: &AgentConfig, connection: &Connection) -> Result<()> {
    let agent = config.id.as_str();
    let Some(resolved) = resolve(shared, config, connection.report()).await? else {
        return Ok(());
    };
    set(config, connection, &resolved).await?;
    tracing::info!(
        agent,
        provider = resolved.provider.id,
        form = %resolved.setting.form,
        "the agent reaches its model through a provider of Gargouille's"
    );
    Ok(())
}

/// How agent `agent`, just started on `connection`, reaches its model: its provider set as on
/// every start (a failure told in it, not failing), its own sign-in as it tells it, or managed
/// by itself.
pub(super) async fn access(shared: &Shared, agent: &str, connection: &Connection) -> Result<ModelAccess> {
    let config = shared
        .agents()
        .agent(agent)
        .cloned()
        .ok_or_else(|| Error::UnknownAgent(agent.to_owned()))?;
    let config = &config;
    let report = connection.report();
    let Some(id) = &config.provider else {
        return Ok(report
            .sign_in_status
            .clone()
            .map_or(ModelAccess::Managed, ModelAccess::SignIn));
    };
    let resolved = match resolve(shared, config, report).await {
        Ok(resolved) => resolved,
        Err(error) => {
            let name = shared
                .providers
                .config()
                .await
                .ok()
                .and_then(|providers| providers.provider(id).map(|provider| provider.name.clone()))
                .unwrap_or_else(|| id.clone());
            return Ok(ModelAccess::Provider(ProviderAccess {
                provider: id.clone(),
                name,
                form: None,
                models: Vec::new(),
                failure: Some(error.to_string()),
            }));
        }
    };
    let Some(resolved) = resolved else {
        unreachable!("an agent with a provider resolves to one or fails")
    };
    let failure = set(config, connection, &resolved)
        .await
        .err()
        .map(|error| error.to_string());
    let form = api_form(&resolved.setting.form).unwrap_or_else(|| unreachable!("one of Gargouille's forms"));
    // Refused (its gateway down, say): not asked again, nor waited for a second time.
    let models = if failure.is_some() {
        Vec::new()
    } else {
        let listing = shared.providers.probe(&resolved.provider, resolved.key.as_ref()).await;
        match listing.form(form) {
            gargouille_llm::FormTest::Speaks { models } => models.clone(),
            _ => Vec::new(),
        }
    };
    Ok(ModelAccess::Provider(ProviderAccess {
        provider: resolved.provider.id.clone(),
        name: resolved.provider.name.clone(),
        form: Some(resolved.setting.form.clone()),
        models,
        failure,
    }))
}

/// What says which of `agents` reach their model through a provider: removed under them, they would
/// stop starting.
pub(crate) fn through_provider(agents: Arc<RwLock<Arc<AgentsConfig>>>) -> UsedBy {
    Box::new(move |id| {
        let agents = agents.read().unwrap_or_else(PoisonError::into_inner);
        agents
            .agents
            .iter()
            .filter(|agent| agent.provider.as_deref() == Some(id))
            .map(|agent| agent.name.clone())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_form_has_its_base_url_and_header() {
        let key = ApiKey::new("sk-s3cret");
        assert_eq!(
            base_url("https://llm.example.com", ApiForm::Anthropic),
            "https://llm.example.com"
        );
        assert_eq!(
            base_url("https://llm.example.com", ApiForm::OpenAi),
            "https://llm.example.com/v1"
        );
        let anthropic = headers(ApiForm::Anthropic, Some(&key));
        assert_eq!(
            (anthropic[0].0.as_str(), anthropic[0].1.expose()),
            ("x-api-key", "sk-s3cret")
        );
        let openai = headers(ApiForm::OpenAi, Some(&key));
        assert_eq!(
            (openai[0].0.as_str(), openai[0].1.expose()),
            ("Authorization", "Bearer sk-s3cret")
        );
        assert!(
            headers(ApiForm::OpenAi, None).is_empty(),
            "a local provider takes no key"
        );
    }
}
