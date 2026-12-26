//! The fake AI providers, and the briefs the local one writes.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use gargouille_engine::Connect;
use gargouille_source::http::{Authorization, Request, Response, Transport, check};

/// An obviously fake key: the one the fake AI provider takes.
pub const FAKE_KEY: &str = "sk-fake-not-a-real-key";

/// AI providers, faked: no network. `https://llm.example.com` speaks both API forms with
/// [`FAKE_KEY`] (2 models in Anthropic's, 3 in OpenAI's) and refuses another key;
/// `http://localhost:11434` speaks OpenAI's only, without a key; nothing else is reachable.
#[derive(Default)]
pub struct FakeLlm {
    /// While set, nothing is reachable.
    pub offline: Arc<std::sync::atomic::AtomicBool>,
    /// When set, the next brief is answered once it is let go.
    pub held_brief: Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>>,
}

pub struct FakeProvider {
    pub url: String,
    pub authorized: bool,
    pub held_brief: Arc<Mutex<Option<futures::channel::oneshot::Receiver<()>>>>,
}

impl Connect for FakeLlm {
    fn connect(
        &self,
        url: &str,
        authorization: Option<Authorization>,
    ) -> gargouille_source::Result<Box<dyn Transport>> {
        if self.offline.load(Ordering::SeqCst) {
            return Ok(Box::new(FakeProvider {
                url: "offline".to_owned(),
                authorized: false,
                held_brief: Arc::clone(&self.held_brief),
            }));
        }
        let authorized = match authorization {
            Some(Authorization::Bearer(key)) => key == FAKE_KEY,
            Some(Authorization::Header { value, .. }) => value == FAKE_KEY,
            _ => false,
        };
        Ok(Box::new(FakeProvider {
            url: url.to_owned(),
            authorized,
            held_brief: Arc::clone(&self.held_brief),
        }))
    }
}

pub fn answer_ok(body: &str, _: &[(&str, &str)]) -> Response {
    Response {
        status: 200,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }
}

pub fn answer_status(status: u16) -> Response {
    Response {
        status,
        ..Response::default()
    }
}

impl Transport for FakeProvider {
    fn send(&self, request: Request) -> BoxFuture<'_, gargouille_source::Result<Response>> {
        let anthropic = request.headers.iter().any(|(name, _)| name == "anthropic-version");
        let response = match self.url.as_str() {
            "https://llm.example.com" if !self.authorized => answer_status(401),
            "https://llm.example.com" if anthropic => answer_ok(
                r#"{"data":[{"id":"claude-a"},{"id":"claude-b"}],"has_more":false,"last_id":"claude-b"}"#,
                &[],
            ),
            "https://llm.example.com" => answer_ok(r#"{"data":[{"id":"a"},{"id":"b"},{"id":"c"}]}"#, &[]),
            // A brief, written by the local model.
            "http://localhost:11434" if request.path.ends_with("/v1/chat/completions") => {
                let body = request.body.as_ref().map_or_else(String::new, ToString::to_string);
                let answer = if body.contains("Change 2") {
                    HANDLED_ANSWER
                } else {
                    BRIEF_ANSWER
                };
                let response = answer_ok(&chat_completion(answer), &[]);
                let held = self.held_brief.lock().unwrap().take();
                return Box::pin(async move {
                    if let Some(held) = held {
                        let _ = held.await;
                    }
                    check(response)
                });
            }
            // OpenRouter: a key for the browser's code, then its models with that key.
            "https://openrouter.ai/api" if request.path == "/v1/auth/keys" => {
                answer_ok(&format!(r#"{{"key":"{FAKE_KEY}","user_id":null}}"#), &[])
            }
            "http://localhost:11434" | "https://openrouter.ai/api" if anthropic => answer_status(404),
            "https://openrouter.ai/api" if !self.authorized => answer_status(401),
            "https://openrouter.ai/api" => answer_ok(r#"{"data":[{"id":"x/small"},{"id":"x/large"}]}"#, &[]),
            "http://localhost:11434" => answer_ok(r#"{"data":[{"id":"small"}]}"#, &[]),
            _ => {
                return Box::pin(async { Err(gargouille_source::Error::Unreachable("nothing listens there".into())) });
            }
        };
        Box::pin(async move { check(response) })
    }
}

/// What the local model writes of an item: a brief suggesting to rerun the failed checks, then to
/// merge.
pub const BRIEF_ANSWER: &str = r#"{"title":"Checks failed on a renamed task","body":"The lint job calls a task the last commit renamed.","why":"Why it is here: your review is asked.","group":"needs_you","actions":[{"id":"rerun_failed","primary":true},{"id":"merge_squash","primary":false}]}"#;

/// What the local model writes of change 2: nothing for the user.
pub const HANDLED_ANSWER: &str = r#"{"title":"Waits on the 1.3 pipeline; nothing for you yet","body":"The release job is queued.","why":"Why it is here: you are mentioned.","group":"handled","actions":[]}"#;

/// `content`, as OpenAI's form answers a chat completion.
pub fn chat_completion(content: &str) -> String {
    format!(
        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":900,"completion_tokens":80}}}}"#,
        content.replace('"', "\\\"")
    )
}

/// `providers.toml` giving briefs to the local model (no key).
pub const BRIEF_PROVIDERS: &str = "version = 1\n\n[[provider]]\nid = \"local\"\nname = \"Local\"\nurl = \"http://localhost:11434\"\nforms = [\"openai\"]\n\n[models]\nbrief = { provider = \"local\", model = \"small\" }\n";
