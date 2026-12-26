//! Gargouille's own model calls ([`gargouille_llm::complete`]): the model of each role from
//! `providers.toml`'s `[models]`, its provider's key from the keychain, every attempt recorded in
//! the store with its cost, and what they spent.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use futures::future::BoxFuture;
use gargouille_llm::{Call, CallError, DEFAULT_MAX_TOKENS, DEFAULT_TIMEOUT, ModelChoice, Prompt, Role, Schema};
use gargouille_model::Timestamp;
use gargouille_store::{NewLlmCall, NewPrice, SpendRow};
use serde_json::Value;

use crate::{Error, Result, Shared};

/// The engine's timer.
struct Tokio;

impl gargouille_llm::Clock for Tokio {
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

pub(crate) async fn model(shared: &Shared, role: Role) -> Result<Option<ModelChoice>> {
    let config = shared.providers.config().await?;
    Ok(config.models.for_role(role).cloned())
}

pub(crate) async fn complete(shared: Arc<Shared>, role: Role, prompt: Prompt, schema: Schema) -> Result<Value> {
    let config = shared.providers.config().await?;
    let choice = config.models.for_role(role).cloned().ok_or(Error::NoModel(role))?;
    call(&shared, role, &choice, prompt, schema).await.result
}

/// A call's answer, and the call it is recorded as (`llm_calls.call`) when an attempt was sent.
pub(crate) struct Answer {
    pub(crate) result: Result<Value>,
    pub(crate) call: Option<i64>,
}

/// Asks `choice` (`role`'s model) `prompt` for one value matching `schema`; every attempt is
/// recorded.
pub(crate) async fn call(shared: &Shared, role: Role, choice: &ModelChoice, prompt: Prompt, schema: Schema) -> Answer {
    match ask(shared, role, choice, prompt, schema).await {
        Ok((result, call)) => Answer { result, call },
        Err(error) => Answer {
            result: Err(error),
            call: None,
        },
    }
}

/// The call's answer and its record; `Err` when it could not be sent at all (its provider is no
/// longer in `providers.toml`…).
async fn ask(
    shared: &Shared,
    role: Role,
    choice: &ModelChoice,
    prompt: Prompt,
    schema: Schema,
) -> Result<(Result<Value>, Option<i64>)> {
    // `[models]` names only providers of the file: one that is not is left out when read.
    let (provider, key) = shared
        .providers
        .configured(&choice.provider)
        .await?
        .ok_or_else(|| Error::UnknownProvider(choice.provider.clone()))?;
    let form = choice.form_for(&provider).ok_or_else(|| {
        Error::Config(format!(
            "provider {:?} speaks no API form Gargouille knows of: test it, or say the model's `form`",
            provider.id
        ))
    })?;
    let transport = shared
        .providers
        .connect(&provider, form, key.as_ref())
        .map_err(|error| {
            let message = error.to_string();
            let message = match &key {
                Some(key) => gargouille_source::http::redact(&message, key.expose()),
                None => message,
            };
            Error::Model(CallError::Failed(message))
        })?;
    let call = Call {
        form,
        model: &choice.model,
        prompt: &prompt,
        schema: &schema,
        max_tokens: choice.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        timeout: DEFAULT_TIMEOUT,
    };
    let called = gargouille_llm::complete(transport.as_ref(), key.as_ref(), &Tokio, &call).await;
    let attempts: Vec<NewLlmCall> = called
        .attempts
        .iter()
        .map(|attempt| NewLlmCall {
            at: Timestamp(
                attempt
                    .sent
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX)),
            ),
            role: role.as_str().to_owned(),
            provider: provider.id.clone(),
            form: form.as_str().to_owned(),
            model: choice.model.clone(),
            mode: attempt.mode.as_str().to_owned(),
            input_tokens: attempt.input_tokens,
            output_tokens: attempt.output_tokens,
            duration_ms: u64::try_from(attempt.duration.as_millis()).unwrap_or(u64::MAX),
            outcome: attempt.outcome.as_str().to_owned(),
            error: attempt.error.clone(),
        })
        .collect();
    let mut recorded = None;
    if !attempts.is_empty() {
        // The answer is not lost for a record that could not be written: the log says so.
        match shared
            .store(move |store| store.write(|w| w.record_llm_call(&attempts)))
            .await
        {
            Ok((call, _)) => recorded = Some(call),
            Err(error) => tracing::warn!("a model call of {role} could not be recorded: {error}"),
        }
    }
    Ok((
        called.result.map(|completion| completion.value).map_err(Error::Model),
        recorded,
    ))
}

pub(crate) async fn spend(shared: &Shared, since: Timestamp, offset_seconds: i32) -> Result<Vec<SpendRow>> {
    shared
        .store(move |store| store.read(|r| r.llm_spend(since, offset_seconds)))
        .await
}

pub(crate) async fn add_price(shared: &Shared, price: NewPrice) -> Result<i64> {
    Ok(shared.store(move |store| store.write(|w| w.add_price(&price))).await?.0)
}
