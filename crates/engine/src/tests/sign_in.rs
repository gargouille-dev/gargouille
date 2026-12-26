//! Signing in to a known provider (OpenRouter): the test plays the browser coming back to the
//! loopback listener, OpenRouter answers from a recording, the key goes to a fake keychain. No
//! network beyond this machine, no real key.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use futures::executor::block_on;
use gargouille_source::http::Method;
use gargouille_source::replay::{ok, status};
use sha2::{Digest as _, Sha256};

use super::TempDir;
use super::providers::{Alone, Keys, Provider, alone};
use crate::{Error, SignInStarted};

const KEY: &str = "sk-or-v1-s3cret";

/// What the page to open says: where the browser comes back, the challenge and the state.
struct Asked {
    port: u16,
    challenge: String,
    state: String,
}

fn asked(sign_in: &SignInStarted) -> Asked {
    let url = reqwest::Url::parse(&sign_in.url).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "https://openrouter.ai");
    assert_eq!(url.path(), "/auth");
    let value = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .unwrap_or_else(|| panic!("no {name} in {url}"))
            .1
            .into_owned()
    };
    assert_eq!(value("code_challenge_method"), "S256");
    let callback = reqwest::Url::parse(&value("callback_url")).unwrap();
    assert_eq!(
        (callback.scheme(), callback.host_str(), callback.path()),
        ("http", Some("localhost"), "/callback")
    );
    Asked {
        port: callback.port().unwrap(),
        challenge: value("code_challenge"),
        state: value("state"),
    }
}

/// The browser asking the listener for `target`: the status line of its answer.
fn browse(port: u16, target: &str) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes())
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer.lines().next().unwrap_or_default().to_owned()
}

fn exchanged(provider: &Provider) {
    provider.openai.on(
        Method::Post,
        "/v1/auth/keys",
        ok(&format!(r#"{{"key":"{KEY}","user_id":"user_1"}}"#), &[]),
    );
}

#[test]
fn a_sign_in_stores_the_key_openrouter_gives_for_the_browsers_code() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    exchanged(&provider);
    let alone = alone(&dir, &provider, &keys);

    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let asked = asked(&sign_in);
    // Another page of this machine cannot end the sign-in with a code of its own.
    assert_eq!(browse(asked.port, "/callback?code=theirs"), "HTTP/1.1 404 Not Found");
    assert_eq!(
        browse(asked.port, "/callback?code=theirs&state=guessed"),
        "HTTP/1.1 404 Not Found"
    );
    assert_eq!(browse(asked.port, "/favicon.ico"), "HTTP/1.1 404 Not Found");
    assert_eq!(
        browse(asked.port, &format!("/callback?code=c0de&state={}", asked.state)),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(block_on(sign_in.done).unwrap(), "openrouter");

    let sent = provider.openai.sent();
    let [request] = sent.as_slice() else { panic!("{sent:?}") };
    let body = request.body.as_ref().unwrap();
    assert_eq!(body["code"], "c0de");
    assert_eq!(body["code_challenge_method"], "S256");
    let verifier = body["code_verifier"].as_str().unwrap();
    assert_eq!(
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        asked.challenge,
        "the verifier sent is the one the page was asked with"
    );
    assert_eq!(
        provider.reached.lock().unwrap().as_slice(),
        [("https://openrouter.ai/api".to_owned(), None)],
        "the exchange carries no key"
    );

    let listed = block_on(alone.providers.list()).unwrap();
    let [configured] = listed.as_slice() else {
        panic!("{listed:?}")
    };
    assert_eq!(
        (
            configured.provider.id.as_str(),
            configured.provider.name.as_str(),
            configured.provider.url.as_str(),
            configured.has_key
        ),
        ("openrouter", "OpenRouter", "https://openrouter.ai/api", true)
    );
    assert_eq!(
        keys.0.lock().unwrap().get("provider/openrouter").map(String::as_str),
        Some(KEY)
    );
    assert_eq!(configured.provider.sign_in.as_deref(), Some("openrouter"));
    let text = std::fs::read_to_string(dir.0.join("providers.toml")).unwrap();
    assert!(!text.contains(KEY), "{text}");
    assert!(text.contains("sign_in = \"openrouter\""), "{text}");

    // Where its owner revokes it: named by its hash, never by the key.
    let page = block_on(alone.providers.key_page("openrouter".into()))
        .unwrap()
        .unwrap();
    let hash = Sha256::digest(KEY.as_bytes())
        .iter()
        .fold(String::new(), |mut hash, byte| {
            let _ = write!(hash, "{byte:02x}");
            hash
        });
    assert_eq!(page, format!("https://openrouter.ai/keys/{hash}"));
}

#[test]
fn a_key_typed_over_a_sign_ins_is_no_longer_signed_in() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    exchanged(&provider);
    let alone = alone(&dir, &provider, &keys);
    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let asked = asked(&sign_in);
    browse(asked.port, &format!("/callback?code=c0de&state={}", asked.state));
    block_on(sign_in.done).unwrap();
    let renamed = |name: &str| crate::NewProvider {
        id: "openrouter".into(),
        name: name.into(),
        url: "https://openrouter.ai/api".into(),
        forms: vec![crate::ApiForm::OpenAi],
    };
    let signed_in = |alone: &Alone| block_on(alone.providers.list()).unwrap()[0].provider.sign_in.clone();

    // Renamed: still the sign-in's key.
    block_on(alone.providers.edit(renamed("Mine"), crate::KeyChange::Keep)).unwrap();
    assert_eq!(signed_in(&alone).as_deref(), Some("openrouter"));

    block_on(alone.providers.edit(
        renamed("Mine"),
        crate::KeyChange::Replace(crate::ApiKey::new("sk-typed")),
    ))
    .unwrap();
    assert_eq!(signed_in(&alone), None);
    assert_eq!(block_on(alone.providers.key_page("openrouter".into())).unwrap(), None);
}

#[test]
fn only_a_known_provider_with_a_sign_in_signs_in() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);
    let error = block_on(alone.providers.sign_in("acme".into())).unwrap_err();
    assert!(matches!(error, Error::SignIn(_)), "{error}");
}

#[test]
fn a_connection_that_says_nothing_does_not_hold_the_browsers() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    exchanged(&provider);
    let alone = alone(&dir, &provider, &keys);

    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let asked = asked(&sign_in);
    // A browser's spare connection, opened first and silent.
    let _spare = std::net::TcpStream::connect(("127.0.0.1", asked.port)).unwrap();
    let before = std::time::Instant::now();
    assert_eq!(
        browse(asked.port, &format!("/callback?code=c0de&state={}", asked.state)),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(block_on(sign_in.done).unwrap(), "openrouter");
    assert!(before.elapsed() < Duration::from_secs(3), "{:?}", before.elapsed());
}

#[test]
fn signing_in_again_replaces_the_key_of_the_provider_at_openrouters_url() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    std::fs::write(
        dir.0.join("providers.toml"),
        "version = 1\n\n[[provider]]\nid = \"openrouter\"\nname = \"A gateway\"\nurl = \"https://gateway.example.com\"\n\n\
         [[provider]]\nid = \"mine\"\nname = \"My OpenRouter\"\nurl = \"https://openrouter.ai/api\"\nforms = [\"openai\"]\n",
    )
    .unwrap();
    keys.0
        .lock()
        .unwrap()
        .insert("provider/mine".into(), "sk-or-old".into());
    exchanged(&provider);
    let alone = alone(&dir, &provider, &keys);

    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let asked = asked(&sign_in);
    browse(asked.port, &format!("/callback?code=c0de&state={}", asked.state));
    assert_eq!(block_on(sign_in.done).unwrap(), "mine");

    let listed = block_on(alone.providers.list()).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|configured| (configured.provider.id.as_str(), configured.provider.name.as_str()))
            .collect::<Vec<_>>(),
        [("openrouter", "A gateway"), ("mine", "My OpenRouter")]
    );
    assert_eq!(
        keys.0.lock().unwrap().get("provider/mine").map(String::as_str),
        Some(KEY)
    );
}

#[test]
fn an_id_taken_by_another_provider_is_left_to_it() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    std::fs::write(
        dir.0.join("providers.toml"),
        "version = 1\n\n[[provider]]\nid = \"openrouter\"\nname = \"A gateway\"\nurl = \"https://gateway.example.com\"\n",
    )
    .unwrap();
    exchanged(&provider);
    let alone = alone(&dir, &provider, &keys);

    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let asked = asked(&sign_in);
    browse(asked.port, &format!("/callback?code=c0de&state={}", asked.state));
    assert_eq!(block_on(sign_in.done).unwrap(), "openrouter-2");
    assert_eq!(
        keys.0.lock().unwrap().get("provider/openrouter-2").map(String::as_str),
        Some(KEY)
    );
    assert!(!keys.0.lock().unwrap().contains_key("provider/openrouter"));
}

#[test]
fn a_code_openrouter_refuses_stores_nothing() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    provider.openai.on(Method::Post, "/v1/auth/keys", status(403));
    let alone = alone(&dir, &provider, &keys);

    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let asked = asked(&sign_in);
    browse(asked.port, &format!("/callback?code=expired&state={}", asked.state));
    let error = block_on(sign_in.done).unwrap_err();
    assert!(matches!(error, Error::SignIn(_)), "{error}");
    assert_eq!(block_on(alone.providers.list()).unwrap().len(), 0);
    assert!(keys.0.lock().unwrap().is_empty());
}

#[test]
fn a_sign_in_given_up_stops_listening() {
    let dir = TempDir::new();
    let (provider, keys) = (Arc::new(Provider::default()), Arc::new(Keys::default()));
    let alone = alone(&dir, &provider, &keys);

    let sign_in = block_on(alone.providers.sign_in("openrouter".into())).unwrap();
    let port = asked(&sign_in).port;
    drop(sign_in);
    let closed = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).is_err()
    });
    assert!(closed, "the listener is still open");
    assert_eq!(provider.openai.sent().len(), 0, "nothing was asked of OpenRouter");
}
