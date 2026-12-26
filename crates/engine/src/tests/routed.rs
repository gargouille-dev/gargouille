//! An agent reaching its model through a provider of Gargouille's: set on every start of its
//! process (ACP `providers/set`, before any session), with the provider's key in the header of
//! the form; a failure or a timeout stops the session with the reason, never falling back to the
//! agent's own sign-in. Against the fake agent as a process, a fake keychain and recorded
//! listings: no network, no real key.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;
use gargouille_model::agent::{
    AgentFailure, ModelAccess, ProviderAccess, ProviderForm, SessionStatus, SignInState, SignInStatus, StartOptions,
};
use gargouille_source::http::Method;
use gargouille_source::replay::ok;
use serde_json::{Value as Json, json};

use super::providers::{Keys, Provider, Reach};
use super::{TempDir, fake_agent};
use crate::{AgentsConfig, AgentsFile, Engine, EngineOptions, Error, NewAgent, SourcesConfig, TokenStore};

/// A key only a fake keychain holds.
const KEY: &str = "sk-routed-s3cret";

/// Claude's provider as claude-agent-acp lists it: Anthropic's form (and clouds').
fn claude_like() -> Json {
    json!([{
        "providerId": "main",
        "supported": ["anthropic", "bedrock", "vertex"],
        "required": true,
        "current": { "apiType": "anthropic", "baseUrl": "https://api.anthropic.com" },
    }])
}

/// Codex's as codex-acp lists it: OpenAI's form.
fn codex_like() -> Json {
    json!([{
        "providerId": "openai",
        "supported": ["openai"],
        "required": true,
        "current": { "apiType": "openai", "baseUrl": "https://api.openai.com/v1" },
    }])
}

/// What the fake agents of `dir` were asked of their providers and sign-in, in order.
fn asked(dir: &TempDir) -> Vec<Json> {
    std::fs::read_to_string(dir.0.join("asked"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn sets(dir: &TempDir) -> Vec<Json> {
    asked(dir)
        .into_iter()
        .filter(|request| request["method"] == "providers/set")
        .map(|request| request["params"].clone())
        .collect()
}

/// `providers.toml` with `company` at `http://localhost:4000`, speaking `forms`.
fn providers_file(dir: &TempDir, forms: &str) {
    std::fs::write(
        dir.0.join("providers.toml"),
        format!(
            "version = 1\n\n[[provider]]\nid = \"company\"\nname = \"Company LiteLLM\"\nurl = \"http://localhost:4000\"\nforms = [{forms}]\n"
        ),
    )
    .unwrap();
}

/// The engine, its fake agent `fake` started with `flags` (its state, pids and requests kept in
/// `dir`), routed through `provider` when given; `company`'s key in the keychain.
fn engine(dir: &TempDir, flags: &[&str], provider: Option<&str>) -> (Engine, Arc<Provider>) {
    let path = dir.0.join("agents.toml");
    let state = dir.0.join("fake-state.json").display().to_string();
    let asked = dir.0.join("asked").display().to_string();
    let mut args = vec![
        "--state".to_owned(),
        state,
        "--asked".to_owned(),
        asked,
        "--resume".to_owned(),
    ];
    args.extend(flags.iter().map(|flag| (*flag).to_owned()));
    let mut file = AgentsFile::open(&path).unwrap();
    file.set_agent(&NewAgent {
        id: "fake".into(),
        name: "Fake".into(),
        command: fake_agent().display().to_string(),
        args,
        env: Vec::new(),
    })
    .unwrap();
    file.set_provider("fake", provider).unwrap();
    file.save().unwrap();
    let keys = Arc::new(Keys::default());
    block_on(keys.put("provider/company", KEY)).unwrap();
    let listing = Arc::new(Provider::default());
    listing.anthropic.on(
        Method::Get,
        "/v1/models",
        ok(
            r#"{"data":[{"id":"claude-opus-5-5"},{"id":"claude-sonnet-5-5"}],"has_more":false}"#,
            &[],
        ),
    );
    listing
        .openai
        .on(Method::Get, "/v1/models", ok(r#"{"data":[{"id":"gpt-5"}]}"#, &[]));
    let engine = Engine::start(EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse("version = 1\n").unwrap(),
        agents: AgentsConfig::load(&path).unwrap(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(Reach(Arc::clone(&listing))),
        kinds: Vec::new(),
        tokens: keys as Arc<dyn TokenStore>,
        poll_interval: Duration::from_secs(3600),
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(super::Offline),
        programs: gargouille_platform::Programs::fixed(gargouille_platform::ProgramPath::from_env()),
    })
    .unwrap();
    (engine, listing)
}

fn start(engine: &Engine, dir: &Path) -> crate::Result<gargouille_model::agent::SessionKey> {
    block_on(engine.start_session("fake".into(), dir.to_owned(), StartOptions::default()))
}

#[test]
fn the_provider_is_set_with_its_key_in_anthropics_header_on_every_start() {
    let dir = TempDir::new();
    providers_file(&dir, "\"openai\", \"anthropic\"");
    let providers = claude_like().to_string();
    let flags = ["--protocol", "2", "--providers", providers.as_str()];
    let (engine, _) = self::engine(&dir, &flags, Some("company"));

    let key = start(&engine, &dir.0).unwrap();

    let expected = json!({
        "providerId": "main",
        "apiType": "anthropic",
        "baseUrl": "http://localhost:4000",
        "headers": { "x-api-key": KEY },
    });
    assert_eq!(sets(&dir), std::slice::from_ref(&expected));

    // Another process of the agent, after a restart: set again before the session is resumed.
    drop(engine);
    let (engine, _) = self::engine(&dir, &flags, Some("company"));
    block_on(engine.resume_session(key)).unwrap();
    assert_eq!(sets(&dir), [expected.clone(), expected]);
    let summary = block_on(engine.session(key)).unwrap().unwrap().summary;
    assert_eq!(summary.status, SessionStatus::Open);
}

#[test]
fn openais_form_takes_v1_in_its_base_url_and_a_bearer_key() {
    let dir = TempDir::new();
    providers_file(&dir, "\"openai\", \"anthropic\"");
    let providers = codex_like().to_string();
    let (engine, _) = self::engine(
        &dir,
        &["--protocol", "2", "--providers", providers.as_str()],
        Some("company"),
    );

    start(&engine, &dir.0).unwrap();

    assert_eq!(
        sets(&dir),
        [json!({
            "providerId": "openai",
            "apiType": "openai",
            "baseUrl": "http://localhost:4000/v1",
            "headers": { "Authorization": format!("Bearer {KEY}") },
        })]
    );
}

#[test]
fn a_refused_provider_stops_the_session_with_the_reason_and_never_the_key() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    let providers = claude_like().to_string();
    let (engine, _) = self::engine(
        &dir,
        &[
            "--protocol",
            "2",
            "--providers",
            providers.as_str(),
            "--fail-provider-set",
            "the gateway is down",
        ],
        Some("company"),
    );

    let error = start(&engine, &dir.0).unwrap_err();

    let message = error.to_string();
    assert!(
        matches!(&error, Error::Agent(AgentFailure::ProviderRefused { .. })),
        "{error:?}"
    );
    assert!(message.contains("the gateway is down"), "{message}");
    assert!(
        !message.contains(KEY) && !format!("{error:?}").contains(KEY),
        "{message}"
    );
    assert!(block_on(engine.sessions()).unwrap().is_empty(), "no session started");
}

#[test]
fn an_agent_not_answering_in_time_stops_the_session() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    let providers = claude_like().to_string();
    let (engine, _) = self::engine(
        &dir,
        &[
            "--protocol",
            "2",
            "--providers",
            providers.as_str(),
            "--hang-provider-set",
        ],
        Some("company"),
    );

    let error = start(&engine, &dir.0).unwrap_err();

    assert!(matches!(&error, Error::ProviderUnusable { .. }), "{error:?}");
    assert!(error.to_string().contains("did not answer"), "{error}");
    assert_eq!(block_on(engine.sessions()).unwrap(), Vec::new());
}

#[test]
fn an_agent_without_providers_keeps_its_own_sign_in() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    // Neither over ACP v1 nor without `providers` is it asked to set one.
    for flags in [&[][..], &["--protocol", "2"][..]] {
        let (engine, _) = self::engine(&dir, flags, None);
        start(&engine, &dir.0).unwrap();
        assert_eq!(sets(&dir), Vec::<Json>::new());
    }
}

#[test]
fn a_provider_chosen_for_an_agent_that_cannot_take_it_stops_the_session() {
    let dir = TempDir::new();
    // OpenAI's form only, and an agent taking Anthropic's.
    providers_file(&dir, "\"openai\"");
    let providers = claude_like().to_string();
    let cases: [(&[&str], &str); 3] = [
        (&[], "does not let Gargouille set"),
        (&["--protocol", "2"], "does not let Gargouille set"),
        (&["--protocol", "2", "--providers", providers.as_str()], "API form"),
    ];
    for (flags, why) in cases {
        let (engine, _) = self::engine(&dir, flags, Some("company"));
        let error = start(&engine, &dir.0).unwrap_err();
        assert!(matches!(&error, Error::ProviderUnusable { .. }), "{error:?}");
        assert!(error.to_string().contains(why), "{error}");
        assert_eq!(sets(&dir), Vec::<Json>::new());
    }
}

#[test]
fn a_provider_agents_use_cannot_be_removed_and_one_gone_stops_their_sessions() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    let providers = claude_like().to_string();
    let (engine, _) = self::engine(
        &dir,
        &["--protocol", "2", "--providers", providers.as_str()],
        Some("company"),
    );

    let refused = block_on(engine.providers().remove("company".into())).unwrap_err();
    assert!(
        matches!(&refused, Error::ProviderInUse { agents, .. } if agents == &["Fake".to_owned()]),
        "{refused:?}"
    );
    assert_eq!(block_on(engine.providers().list()).unwrap().len(), 1, "still there");

    // Taken out of the file by hand: the agent's sessions do not start, and say why.
    std::fs::write(dir.0.join("providers.toml"), "version = 1\n").unwrap();
    let error = start(&engine, &dir.0).unwrap_err();
    assert!(matches!(&error, Error::ProviderUnusable { .. }), "{error:?}");
    assert!(error.to_string().contains("not in providers.toml"), "{error}");
}

#[test]
fn the_agents_and_their_check_tell_how_each_reaches_its_model() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    let providers = claude_like().to_string();
    let status = json!({ "state": "unauthenticated" }).to_string();
    let flags = [
        "--protocol",
        "2",
        "--providers",
        providers.as_str(),
        "--auth-status",
        status.as_str(),
    ];

    // Routed: through the provider, its models as it lists them in that form; not the
    // agent's own `unauthenticated`.
    let (engine, _) = self::engine(&dir, &flags, Some("company"));
    let fake = block_on(engine.agents())
        .unwrap()
        .into_iter()
        .find(|agent| agent.id == "fake")
        .unwrap();
    assert_eq!(fake.provider.as_deref(), Some("company"));
    let checked = block_on(engine.check_agent("fake".into())).unwrap();
    assert_eq!(
        checked.access,
        ModelAccess::Provider(ProviderAccess {
            provider: "company".into(),
            name: "Company LiteLLM".into(),
            form: Some(ProviderForm::Anthropic),
            models: vec!["claude-opus-5-5".into(), "claude-sonnet-5-5".into()],
            failure: None,
        })
    );
    assert_eq!(sets(&dir).len(), 1, "set as on every start");
    drop(engine);

    // Its own sign-in, as it tells it.
    let (engine, _) = self::engine(&dir, &flags, None);
    let checked = block_on(engine.check_agent("fake".into())).unwrap();
    assert_eq!(
        checked.access,
        ModelAccess::SignIn(SignInStatus {
            state: SignInState::Unauthenticated,
            accounts: Vec::new(),
        })
    );
    drop(engine);

    // Managed by itself: it tells nothing.
    let (engine, _) = self::engine(&dir, &[], None);
    assert_eq!(
        block_on(engine.check_agent("fake".into())).unwrap().access,
        ModelAccess::Managed
    );
    drop(engine);

    // A provider it cannot be set to: told, not failing the check.
    let refusing = [&flags[..], &["--fail-provider-set", "the gateway is down"]].concat();
    let (engine, _) = self::engine(&dir, &refusing, Some("company"));
    let ModelAccess::Provider(access) = block_on(engine.check_agent("fake".into())).unwrap().access else {
        panic!("routed");
    };
    let failure = access.failure.unwrap();
    assert!(
        failure.contains("the gateway is down") && !failure.contains(KEY),
        "{failure}"
    );
}

#[test]
fn a_key_never_goes_to_another_machine_over_plain_http() {
    let dir = TempDir::new();
    std::fs::write(
        dir.0.join("providers.toml"),
        "version = 1\n\n[[provider]]\nid = \"company\"\nname = \"Company LiteLLM\"\nurl = \"http://llm.lan:4000\"\nforms = [\"anthropic\"]\n",
    )
    .unwrap();
    let providers = claude_like().to_string();
    let (engine, _) = self::engine(
        &dir,
        &["--protocol", "2", "--providers", providers.as_str()],
        Some("company"),
    );

    let error = start(&engine, &dir.0).unwrap_err();

    assert!(matches!(&error, Error::ProviderUnusable { .. }), "{error:?}");
    assert!(error.to_string().contains("only sent over HTTPS"), "{error}");
    assert_eq!(sets(&dir), Vec::<Json>::new(), "nothing sent to the agent");
}

#[test]
fn the_provider_and_its_key_are_read_as_one_change_left_them() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    let providers = claude_like().to_string();
    let (engine, _) = self::engine(
        &dir,
        &["--protocol", "2", "--providers", providers.as_str()],
        Some("company"),
    );
    let engine = Arc::new(engine);

    // A change to the provider holds the lock: the agent's provider waits for it to end.
    let changing = block_on(engine.shared.providers.hold());
    let starting = std::thread::spawn({
        let (engine, dir) = (Arc::clone(&engine), dir.0.clone());
        move || start(&engine, &dir).map(|_| ())
    });
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(sets(&dir), Vec::<Json>::new(), "not read while a change is under way");
    drop(changing);

    starting.join().unwrap().unwrap();
    assert_eq!(sets(&dir).len(), 1);
}

#[test]
fn a_provider_the_agent_refused_is_not_asked_for_its_models() {
    let dir = TempDir::new();
    providers_file(&dir, "\"anthropic\"");
    let providers = claude_like().to_string();
    let (engine, listing) = self::engine(
        &dir,
        &[
            "--protocol",
            "2",
            "--providers",
            providers.as_str(),
            "--fail-provider-set",
            "the gateway is down",
        ],
        Some("company"),
    );

    let ModelAccess::Provider(access) = block_on(engine.check_agent("fake".into())).unwrap().access else {
        panic!("routed");
    };

    assert!(access.failure.is_some());
    assert_eq!(access.models, Vec::<String>::new());
    assert!(listing.reached.lock().unwrap().is_empty(), "not asked again");
}
