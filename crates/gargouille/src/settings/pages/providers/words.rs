//! What the providers' tests found, and how each looks, in words and marks.

use gargouille_engine::{ApiForm, FormTest, KnownProvider, ProviderTest};

use crate::text;

/// The API forms in the order they are shown, as the mockups show them: Anthropic's first.
pub(super) const SHOWN_FORMS: [ApiForm; 2] = [ApiForm::Anthropic, ApiForm::OpenAi];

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
