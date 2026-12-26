//! LLM providers, on their own but where the engine matters: `providers.toml` changed in place, keys
//! in a fake keychain, tests against recorded answers. No network, no real key.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures::executor::block_on;
use futures::future::BoxFuture;
use gargouille_source::http::{Authorization, Method, Request, Response, Transport};
use gargouille_source::replay::{Replay, ok, status};

use super::TempDir;
use crate::providers::Registry;
use crate::{
    AgentsConfig, ApiForm, ApiKey, Connect, Engine, EngineOptions, Error, FormTest, KeyChange, ModelChoice,
    NewProvider, Providers, SourcesConfig, TokenStore,
};

pub(super) const KEY: &str = "sk-test-s3cret";

/// The keychain, in memory; refuses to store while `refuse` is set.
#[derive(Default)]
pub(super) struct Keys(pub(super) Mutex<HashMap<String, String>>, AtomicBool);

impl Keys {
    fn get(&self, account: &str) -> Option<String> {
        self.0.lock().unwrap().get(account).cloned()
    }
}

impl TokenStore for Keys {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, crate::Result<Option<String>>> {
        Box::pin(async move { Ok(Keys::get(self, account)) })
    }

    fn put<'a>(&'a self, account: &'a str, secret: &'a str) -> BoxFuture<'a, crate::Result<()>> {
        if self.1.load(Ordering::SeqCst) {
            return Box::pin(async { Err(Error::Secrets("the keychain is locked".into())) });
        }
        self.0.lock().unwrap().insert(account.to_owned(), secret.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn remove<'a>(&'a self, account: &'a str) -> BoxFuture<'a, crate::Result<()>> {
        self.0.lock().unwrap().remove(account);
        Box::pin(async { Ok(()) })
    }
}

/// A provider answering OpenAI's form with `openai`'s responses and Anthropic's with
/// `anthropic`'s; keeps the URL and key each test reached it with.
#[derive(Default)]
pub(super) struct Provider {
    pub(super) openai: Replay,
    pub(super) anthropic: Replay,
    pub(super) reached: Mutex<Vec<(String, Option<Authorization>)>>,
    /// When set, answers wait until it is `true`.
    gate: Mutex<Option<tokio::sync::watch::Receiver<bool>>>,
    /// When set, each answer waits for a permit of its own.
    pub(super) permits: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
}

struct Via(Arc<Provider>);

impl Transport for Via {
    fn send(&self, request: Request) -> BoxFuture<'_, gargouille_source::Result<Response>> {
        let gate = self.0.gate.lock().unwrap().clone();
        let permits = self.0.permits.lock().unwrap().clone();
        Box::pin(async move {
            if let Some(mut gate) = gate {
                gate.wait_for(|open| *open).await.unwrap();
            }
            if let Some(permits) = permits {
                permits.acquire().await.unwrap().forget();
            }
            if request.headers.iter().any(|(name, _)| name == "anthropic-version") {
                self.0.anthropic.send(request).await
            } else {
                self.0.openai.send(request).await
            }
        })
    }
}

/// How the engine reaches `Provider`.
pub(super) struct Reach(pub(super) Arc<Provider>);

impl Connect for Reach {
    fn connect(
        &self,
        url: &str,
        authorization: Option<Authorization>,
    ) -> gargouille_source::Result<Box<dyn Transport>> {
        self.0.reached.lock().unwrap().push((url.to_owned(), authorization));
        Ok(Box::new(Via(Arc::clone(&self.0))))
    }
}

impl Provider {
    /// Speaks OpenAI's form only, listing `gpt-5`.
    fn openai_only(self: &Arc<Self>) {
        self.openai
            .on(Method::Get, "/v1/models", ok(r#"{"data":[{"id":"gpt-5"}]}"#, &[]));
        self.anthropic.on(Method::Get, "/v1/models", status(404));
    }
}

pub(super) fn start(dir: &TempDir, provider: &Arc<Provider>, keys: &Arc<Keys>) -> Engine {
    start_with(dir, &dir.0.join("providers.toml"), provider, keys)
}

fn start_with(dir: &TempDir, providers: &Path, provider: &Arc<Provider>, keys: &Arc<Keys>) -> Engine {
    Engine::start(EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse("version = 1\n").unwrap(),
        agents: AgentsConfig::default(),
        providers: providers.to_owned(),
        llm: Arc::new(Reach(Arc::clone(provider))),
        kinds: Vec::new(),
        tokens: Arc::clone(keys) as Arc<dyn TokenStore>,
        poll_interval: Duration::from_secs(3600),
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(super::Offline),
        programs: gargouille_platform::Programs::fixed(gargouille_platform::ProgramPath::from_env()),
    })
    .unwrap()
}

/// The providers of `dir`'s `providers.toml` on their own: no engine, no database.
pub(super) struct Alone {
    pub(super) providers: Providers,
    /// How many times `[models]` was said to change.
    models_changed: Arc<AtomicUsize>,
    _runtime: tokio::runtime::Runtime,
}

pub(super) fn alone(dir: &TempDir, provider: &Arc<Provider>, keys: &Arc<Keys>) -> Alone {
    alone_with(&dir.0.join("providers.toml"), provider, keys, &[])
}

/// [`alone`], on the file at `path`, every provider used by `agents`.
fn alone_with(path: &Path, provider: &Arc<Provider>, keys: &Arc<Keys>, agents: &'static [&str]) -> Alone {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let models_changed = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&models_changed);
    let registry = Arc::new_cyclic(|registry: &Weak<Registry>| {
        let registry = Weak::clone(registry);
        Registry::new(
            path.to_owned(),
            Arc::clone(keys) as Arc<dyn TokenStore>,
            Arc::new(Reach(Arc::clone(provider))),
            Box::new(|_| agents.iter().map(ToString::to_string).collect()),
            Box::new(move || {
                let (counted, registry) = (Arc::clone(&counted), registry.upgrade().unwrap());
                Box::pin(async move {
                    // It may ask the providers anything: it would wait for ever if they were held.
                    registry.configured("company").await.unwrap();
                    counted.fetch_add(1, Ordering::SeqCst);
                })
            }),
        )
    });
    Alone {
        providers: Providers::new(registry, runtime.handle().clone()),
        models_changed,
        _runtime: runtime,
    }
}

fn company() -> NewProvider {
    NewProvider {
        id: "company".into(),
        name: "Company LiteLLM".into(),
        url: "https://litellm.example.com/v1".into(),
        forms: vec![ApiForm::OpenAi],
    }
}

#[test]
fn a_provider_is_added_with_its_key_in_the_keychain_never_in_the_file() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);

    block_on(alone.providers.add(company(), Some(ApiKey::new(KEY)))).unwrap();
    block_on(alone.providers.add(
        NewProvider {
            id: "ollama".into(),
            name: "Ollama".into(),
            url: "http://localhost:11434".into(),
            forms: Vec::new(),
        },
        None,
    ))
    .unwrap();

    let listed = block_on(alone.providers.list()).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|configured| (
                configured.provider.id.as_str(),
                configured.provider.url.as_str(),
                configured.has_key
            ))
            .collect::<Vec<_>>(),
        [
            ("company", "https://litellm.example.com", true),
            ("ollama", "http://localhost:11434", false)
        ]
    );
    assert_eq!(keys.get("provider/company").as_deref(), Some(KEY));
    let text = std::fs::read_to_string(dir.0.join("providers.toml")).unwrap();
    assert!(text.starts_with("version = 1\n") && !text.contains(KEY), "{text}");
    assert!(!format!("{listed:?}").contains(KEY));

    let taken = block_on(alone.providers.add(company(), Some(ApiKey::new("sk-other")))).unwrap_err();
    assert!(taken.to_string().contains("already configured"), "{taken}");
    assert_eq!(
        keys.get("provider/company").as_deref(),
        Some(KEY),
        "the key of a refused add is not stored"
    );
}

#[test]
fn an_edit_keeps_replaces_or_removes_the_key_and_a_removal_takes_it_away() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    std::fs::write(
        dir.0.join("providers.toml"),
        "version = 1\n\n# The company's.\n[[provider]]\nid = \"company\"\nname = \"Old\"\nurl = \"https://old.example.com\"\n",
    )
    .unwrap();
    keys.0.lock().unwrap().insert("provider/company".into(), KEY.into());
    let alone = alone(&dir, &provider, &keys);

    block_on(alone.providers.edit(company(), KeyChange::Keep)).unwrap();
    assert_eq!(keys.get("provider/company").as_deref(), Some(KEY));
    let text = std::fs::read_to_string(dir.0.join("providers.toml")).unwrap();
    assert!(
        text.contains("# The company's.\n") && text.contains("name = \"Company LiteLLM\""),
        "{text}"
    );

    block_on(
        alone
            .providers
            .edit(company(), KeyChange::Replace(ApiKey::new("sk-test-new"))),
    )
    .unwrap();
    assert_eq!(keys.get("provider/company").as_deref(), Some("sk-test-new"));
    block_on(alone.providers.edit(company(), KeyChange::Remove)).unwrap();
    assert_eq!(keys.get("provider/company"), None);

    keys.0.lock().unwrap().insert("provider/company".into(), KEY.into());
    block_on(alone.providers.remove("company".into())).unwrap();
    assert_eq!(keys.get("provider/company"), None);
    assert_eq!(block_on(alone.providers.list()).unwrap(), []);
    assert!(matches!(
        block_on(alone.providers.remove("company".into())),
        Err(Error::UnknownProvider(id)) if id == "company"
    ));
    assert!(matches!(
        block_on(alone.providers.edit(company(), KeyChange::Keep)),
        Err(Error::UnknownProvider(_))
    ));
}

#[test]
fn a_test_uses_the_stored_key_and_records_the_forms_found() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    block_on(alone.providers.add(
        NewProvider {
            forms: Vec::new(),
            ..company()
        },
        Some(ApiKey::new(KEY)),
    ))
    .unwrap();
    provider.openai_only();

    let test = block_on(alone.providers.test("company".into())).unwrap();

    assert_eq!(
        test.openai,
        FormTest::Speaks {
            models: vec!["gpt-5".into()]
        }
    );
    assert_eq!(test.anthropic, FormTest::NotFound);
    let reached = provider.reached.lock().unwrap().clone();
    assert!(reached.contains(&(
        "https://litellm.example.com".to_owned(),
        Some(Authorization::Bearer(KEY.into()))
    )));
    let listed = block_on(alone.providers.list()).unwrap();
    assert_eq!(
        listed[0].provider.forms,
        [ApiForm::OpenAi],
        "what the test found is recorded"
    );
    assert!(matches!(
        block_on(alone.providers.test("nowhere".into())),
        Err(Error::UnknownProvider(_))
    ));
}

#[test]
fn an_unsaved_provider_is_tested_without_storing_anything() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    provider.openai_only();

    let test = block_on(
        alone
            .providers
            .test_new("https://litellm.example.com/v1/".into(), Some(ApiKey::new(KEY))),
    )
    .unwrap();

    assert_eq!(test.forms(), [ApiForm::OpenAi]);
    assert_eq!(provider.reached.lock().unwrap()[0].0, "https://litellm.example.com");
    assert_eq!(*keys.0.lock().unwrap(), HashMap::new());
    assert!(!dir.0.join("providers.toml").exists());
    assert!(block_on(alone.providers.test_new("litellm.example.com".into(), None)).is_err());
}

#[test]
fn a_providers_file_is_checked_at_start_and_its_unknown_keys_are_warnings() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    std::fs::write(dir.0.join("providers.toml"), "version = 1\ndefault = \"x\"\n").unwrap();
    let engine = start(&dir, &provider, &keys);
    assert_eq!(
        engine.config_warnings(),
        ["providers.toml: `default` is unknown to this version, left out"]
    );
    drop(engine);

    std::fs::write(dir.0.join("providers.toml"), "[[provider]]\n").unwrap();
    let options = EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse("version = 1\n").unwrap(),
        agents: AgentsConfig::default(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(Reach(Arc::clone(&provider))),
        kinds: Vec::new(),
        tokens: keys,
        poll_interval: Duration::from_secs(3600),
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(super::Offline),
        programs: gargouille_platform::Programs::fixed(gargouille_platform::ProgramPath::from_env()),
    };
    assert!(Engine::start(options).is_err(), "no version, no fallback");
}

#[test]
fn an_edit_the_keychain_refuses_changes_nothing() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    block_on(alone.providers.add(company(), Some(ApiKey::new(KEY)))).unwrap();
    keys.1.store(true, Ordering::SeqCst);

    let moved = NewProvider {
        url: "https://elsewhere.example.com".into(),
        ..company()
    };
    let refused = block_on(
        alone
            .providers
            .edit(moved, KeyChange::Replace(ApiKey::new("sk-test-new"))),
    );

    assert!(matches!(refused, Err(Error::Secrets(_))), "{refused:?}");
    let listed = block_on(alone.providers.list()).unwrap();
    assert_eq!(
        listed[0].provider.url, "https://litellm.example.com",
        "the old key never goes with a new URL"
    );
    assert_eq!(keys.get("provider/company").as_deref(), Some(KEY));
}

#[cfg(unix)]
#[test]
fn an_edit_whose_file_cannot_be_saved_puts_the_old_key_back() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = TempDir::new();
    let config = dir.0.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone_with(&config.join("providers.toml"), &provider, &keys, &[]);
    block_on(alone.providers.add(company(), Some(ApiKey::new(KEY)))).unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(config.join("probe"), "").is_ok() {
        // Running as root: nothing is read-only, nothing to test.
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let moved = NewProvider {
        url: "https://elsewhere.example.com".into(),
        ..company()
    };
    let failed = block_on(
        alone
            .providers
            .edit(moved, KeyChange::Replace(ApiKey::new("sk-test-new"))),
    );
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(failed, Err(Error::Config(_))), "{failed:?}");
    assert_eq!(
        keys.get("provider/company").as_deref(),
        Some(KEY),
        "the old key is back"
    );
    assert_eq!(
        block_on(alone.providers.list()).unwrap()[0].provider.url,
        "https://litellm.example.com"
    );
}

#[test]
fn a_test_overtaken_by_an_edit_records_nothing() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    block_on(alone.providers.add(
        NewProvider {
            forms: Vec::new(),
            ..company()
        },
        Some(ApiKey::new(KEY)),
    ))
    .unwrap();
    provider.openai_only();
    let (open, gate) = tokio::sync::watch::channel(false);
    *provider.gate.lock().unwrap() = Some(gate);

    let test = alone.providers.test("company".into());
    super::eventually(|| provider.reached.lock().unwrap().len() == 2);
    block_on(alone.providers.edit(
        NewProvider {
            forms: vec![ApiForm::Anthropic],
            ..company()
        },
        KeyChange::Replace(ApiKey::new("sk-test-new")),
    ))
    .unwrap();
    open.send(true).unwrap();

    assert!(block_on(test).unwrap().openai.speaks(), "the old key's answer");
    assert_eq!(
        block_on(alone.providers.list()).unwrap()[0].provider.forms,
        [ApiForm::Anthropic],
        "what the edit says stays"
    );
}

#[test]
fn an_empty_stored_key_is_no_key() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    block_on(alone.providers.add(company(), None)).unwrap();
    keys.0.lock().unwrap().insert("provider/company".into(), String::new());
    provider.openai_only();

    block_on(alone.providers.test("company".into())).unwrap();

    let reached = provider.reached.lock().unwrap().clone();
    assert!(
        reached.iter().all(|(_, authorization)| authorization.is_none()),
        "{reached:?}"
    );
    assert!(!block_on(alone.providers.list()).unwrap()[0].has_key);
}

#[test]
fn a_provider_agents_use_is_not_removed_under_them() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone_with(&dir.0.join("providers.toml"), &provider, &keys, &["Claude"]);
    block_on(alone.providers.add(company(), Some(ApiKey::new(KEY)))).unwrap();

    assert!(matches!(
        block_on(alone.providers.remove("company".into())),
        Err(Error::ProviderInUse { provider, agents }) if provider == "company" && agents == ["Claude"]
    ));
    assert_eq!(block_on(alone.providers.list()).unwrap().len(), 1);
    assert_eq!(keys.get("provider/company").as_deref(), Some(KEY));
}

#[test]
fn a_change_of_the_models_is_told_and_no_other() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    let providers = &alone.providers;
    // Since last asked: told by the time the change that did it answered.
    let told = |what: &str, times: usize| {
        assert_eq!(alone.models_changed.swap(0, Ordering::SeqCst), times, "{what}");
    };

    block_on(providers.add(company(), None)).unwrap();
    block_on(providers.edit(company(), KeyChange::Replace(ApiKey::new(KEY)))).unwrap();
    told("a provider added, then changed", 0);
    let choice = ModelChoice {
        provider: "company".into(),
        model: "gpt-5".into(),
        form: None,
        max_tokens: None,
    };
    let unknown = ModelChoice {
        provider: "nowhere".into(),
        ..choice.clone()
    };
    assert!(block_on(providers.set_model(None, Some(unknown))).is_err());
    told("a model refused", 0);
    block_on(providers.set_model(None, Some(choice))).unwrap();
    told("a model chosen", 1);
    block_on(providers.remove("company".into())).unwrap();
    told("its provider removed, the model with it", 1);
    block_on(providers.add(company(), None)).unwrap();
    block_on(providers.remove("company".into())).unwrap();
    told("a provider no model named", 0);
}

#[test]
fn once_the_engine_stopped_its_providers_say_so() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let engine = start(&dir, &provider, &keys);
    let providers = engine.providers();
    assert_eq!(block_on(providers.list()).unwrap(), []);

    let released = engine.released();
    drop(engine);
    block_on(released);
    assert!(matches!(block_on(providers.list()), Err(Error::Stopped)));
}
