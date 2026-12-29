//! The recorder against the fake agent, without a terminal: a session recorded, scrubbed, then
//! replayed by `fake-agent --replay` to a [`Connection`] gives the same updates as the fake agent
//! itself. The pipeline's end-to-end test.

#[path = "support/here.rs"]
mod here;

use std::path::Path;

use gargouille_agent::recorder::{Input, Machine, Options, Recorded, Scrubber, record};
use gargouille_agent::recording::{ROOT, Side};
use gargouille_model::agent::{PermissionAnswer, QuestionAnswer, RequestId, SessionId, Update, Value};
use gargouille_sandbox::Command;
use serde_json::json;
use tokio::sync::mpsc;

fn fake_agent(args: &[&str]) -> Command {
    Command {
        program: env!("CARGO_BIN_EXE_fake-agent").into(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        ..Command::default()
    }
}

async fn recorded(lines: &[&str]) -> (Recorded, String) {
    let options = Options {
        agent: fake_agent(&[]),
        scenario: "test".into(),
        folder: None,
        resume: None,
    };
    let mut out = Vec::new();
    let recorded = record(&options, &*here::host(), Input::lines(lines.iter().copied()), &mut out)
        .await
        .unwrap();
    (recorded, String::from_utf8(out).unwrap())
}

/// The answer the recorder gives the question form for [`RECORDED`]'s lines.
fn recorded_answer() -> QuestionAnswer {
    QuestionAnswer::Accept(vec![
        ("age".into(), Value::Integer(36)),
        ("colour".into(), Value::Text("green".into())),
        ("days".into(), Value::Choices(vec!["mon".into(), "wed".into()])),
        ("name".into(), Value::Text("Ada".into())),
        ("ratio".into(), Value::Number(0.5)),
        ("size".into(), Value::Text("l".into())),
        // Its default.
        ("tea".into(), Value::Boolean(true)),
    ])
}

/// A session: a permission allowed always, the question form answered (by field, in the agent's
/// order: name, email, birthday, age, ratio, tea, colour, size, days, tools, mood), a cancelled
/// turn.
const RECORDED: &[&str] = &[
    "hello",
    "permission",
    "2",
    "question",
    "Ada",
    "",
    "",
    "36",
    "0.5",
    "",
    "green",
    "l",
    "mon,wed",
    "",
    "",
    "wait",
    ":cancel",
    ":quit",
];

/// The steps the recording covers, by a connection to `agent`, answering as the developer did:
/// what it streamed, request and session ids left out (they differ between connections, and
/// between processes).
async fn steps(agent: &Command, folder: &Path) -> Vec<Update> {
    let (events, mut received) = mpsc::unbounded_channel();
    let connection = here::start(agent, folder, move |event| {
        let _ = events.send(event);
    })
    .await
    .unwrap();
    let session = connection.new_session(folder).await.unwrap();
    let mut streamed = Vec::new();
    connection.prompt_text(&session, "hello").await.unwrap();
    for prompt in ["permission", "question"] {
        let (stop, ()) = tokio::join!(connection.prompt_text(&session, prompt), async {
            loop {
                let update = received.recv().await.unwrap().update;
                streamed.push(update.clone());
                match update {
                    Update::PermissionRequested(request) => {
                        let allow = PermissionAnswer::Selected("allow-always".into());
                        break connection.answer_permission(request.id, allow).unwrap();
                    }
                    Update::QuestionAsked(question) => {
                        break connection.answer_question(question.id, recorded_answer()).unwrap();
                    }
                    _ => {}
                }
            }
        });
        stop.unwrap();
    }
    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "wait"), async {
        tokio::task::yield_now().await;
        connection.cancel(&session).unwrap();
    });
    stop.unwrap();
    connection.stop().await.unwrap();
    streamed.extend(std::iter::from_fn(|| {
        received.try_recv().ok().map(|event| event.update)
    }));
    streamed.into_iter().map(without_ids).collect()
}

fn without_ids(update: Update) -> Update {
    match update {
        Update::PermissionRequested(mut request) => {
            request.id = RequestId(0);
            request.session = SessionId(String::new());
            Update::PermissionRequested(request)
        }
        Update::QuestionAsked(mut question) => {
            question.id = RequestId(0);
            question.session = None;
            Update::QuestionAsked(question)
        }
        Update::RequestClosed { why, .. } => Update::RequestClosed { id: RequestId(0), why },
        Update::RequestAnswered { answer, .. } => Update::RequestAnswered {
            id: RequestId(0),
            answer,
        },
        update => update,
    }
}

#[tokio::test]
async fn a_recorded_session_replays_with_the_same_updates() {
    let (recorded, shown) = recorded(RECORDED).await;
    assert!(!recorded.root.exists(), "the throwaway folder is removed");
    for expected in [
        "agent: Hello, world",
        "[permission] selected allow-always",
        r#"agent: accepted {"age":36,"colour":"green","days":["mon","wed"],"name":"Ada","ratio":0.5,"size":"l","tea":true}"#,
        "[cancel]",
        "agent: late",
        "[end] \"cancelled\"",
    ] {
        assert!(shown.contains(expected), "{expected} in:\n{shown}");
    }
    let mut recording = recorded.recording;
    assert_eq!(recording.header.agent.name, "fake-agent");
    let summary = Scrubber::new(&recorded.root, &Machine::default()).scrub(&mut recording);
    assert_eq!(summary.replaced.get(ROOT), Some(&1));
    let file = std::env::temp_dir().join(format!("gargouille-recording-{}.jsonl", std::process::id()));
    std::fs::write(&file, recording.to_jsonl()).unwrap();

    let folder = std::env::temp_dir();
    let live = steps(&fake_agent(&[]), &folder).await;
    let replayed = steps(&fake_agent(&["--replay", &file.display().to_string()]), &folder).await;
    let _ = std::fs::remove_file(&file);

    assert!(live.len() > 10, "{live:?}");
    for asked in [
        "PermissionRequested",
        "QuestionAsked",
        "RequestAnswered",
        "RequestClosed",
    ] {
        assert!(format!("{live:?}").contains(asked), "{asked} in {live:?}");
    }
    assert_eq!(replayed, live);
}

#[tokio::test]
async fn the_recorder_answers_permissions_and_questions_and_sets_options() {
    let (recorded, shown) = recorded(&[
        "permission",
        "9",
        "1",
        "question",
        // name, email, birthday, age, ratio
        "Ada",
        "",
        "",
        "",
        "",
        // tea
        "maybe",
        "yes",
        // colour, size, days, tools, mood
        "",
        "",
        "",
        "",
        "",
        "url-question",
        ":set model fast",
        ":quit",
    ])
    .await;

    for expected in [
        "  1. Allow (allow, allow_once)",
        "a number from 1 to 4, or c",
        "agent: selected allow",
        "[question] Who are you?",
        "  name (string, required)",
        "true or false",
        r#"agent: accepted {"age":30,"name":"Ada","tea":true}"#,
        r#"[question] mode "url" not supported: refused (-32602)"#,
        "agent: refused -32602",
        "[error]",
    ] {
        assert!(shown.contains(expected), "{expected} in:\n{shown}");
    }
    let sent: Vec<_> = recorded
        .recording
        .lines
        .iter()
        .filter(|line| line.from == Side::Client)
        .map(|line| &line.message)
        .collect();
    // `initialize` twice: v2, then v1 again for this agent speaking v1 only.
    let session = sent[3]["params"]["sessionId"].clone();
    assert_eq!(
        sent[4]["result"],
        json!({ "outcome": { "outcome": "selected", "optionId": "allow" } })
    );
    assert_eq!(
        sent[6]["result"],
        json!({ "action": "accept", "content": { "age": 30, "name": "Ada", "tea": true } })
    );
    assert_eq!(sent[8]["error"]["code"], -32602);
    assert_eq!(sent[9]["method"], "session/set_config_option");
    assert_eq!(
        sent[9]["params"],
        json!({ "sessionId": session, "configId": "model", "value": "fast" })
    );
}

#[tokio::test]
async fn the_recorder_advertises_what_gargouille_will_handle() {
    let (recorded, _) = recorded(&[":quit"]).await;

    // Asking for v2 first, as Gargouille does: forms, the rest needing no capability.
    let initialize = &recorded.recording.lines[0].message;
    assert_eq!(initialize["method"], "initialize");
    assert_eq!(initialize["params"]["protocolVersion"], 2);
    assert_eq!(initialize["params"]["info"]["name"], "gargouille");
    assert_eq!(
        initialize["params"]["capabilities"],
        json!({ "elicitation": { "form": {} } })
    );
    // This agent answers 1: asked again in v1, with what v1 has words for.
    let initialize = &recorded
        .recording
        .lines
        .iter()
        .filter(|line| line.from == Side::Client)
        .nth(1)
        .unwrap()
        .message;
    assert_eq!(initialize["method"], "initialize");
    assert_eq!(initialize["params"]["protocolVersion"], 1);
    assert_eq!(initialize["params"]["clientInfo"]["name"], "gargouille");
    let capabilities = &initialize["params"]["clientCapabilities"];
    assert_eq!(capabilities["plan"], json!({}));
    assert_eq!(capabilities["elicitation"], json!({ "form": {} }));
    assert_eq!(capabilities["subagents"], json!({}));
    assert_eq!(
        capabilities["session"],
        json!({ "notices": {}, "compaction": {}, "configOptions": { "boolean": {} } })
    );
    assert_eq!(capabilities["terminal"], json!(false));
    assert_eq!(
        capabilities["fs"],
        json!({ "readTextFile": false, "writeTextFile": false })
    );
}

#[tokio::test]
async fn the_recorder_records_a_v2_agent_turn_to_its_idle_state() {
    let options = Options {
        agent: fake_agent(&["--protocol", "2"]),
        scenario: "test".into(),
        folder: None,
        resume: None,
    };
    let mut out = Vec::new();
    let recorded = record(
        &options,
        &*here::host(),
        Input::lines(["hello", "permission", "1", ":quit"]),
        &mut out,
    )
    .await
    .unwrap();
    let shown = String::from_utf8(out).unwrap();
    for expected in [
        "protocol 2",
        "[state] running",
        "[state] idle end_turn",
        "[end] \"end_turn\"",
        "agent: selected allow",
    ] {
        assert!(shown.contains(expected), "{expected} in:\n{shown}");
    }
    // One `initialize`, in v2.
    let initializes = recorded
        .recording
        .lines
        .iter()
        .filter(|line| line.message["method"] == "initialize")
        .count();
    assert_eq!(initializes, 1);
}
