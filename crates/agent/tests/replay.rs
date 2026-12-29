//! Recordings played to a [`Connection`]: the committed ones (`tests/recordings`), in-process and
//! through `fake-agent --replay`; a client that strays from the recording fails with the
//! difference.

#[path = "support/here.rs"]
mod here;

use std::path::PathBuf;
use std::time::Duration;

use gargouille_agent::recording::Recording;
use gargouille_agent::replay::{Pace, Replay, ReplayError};
use gargouille_agent::{Connection, Error, SessionSetup};
use gargouille_model::agent::{
    AgentFailure, Command, ConfigValue, Cost, Event, MessageChunk, MessageRole, Patch, PermissionAnswer,
    QuestionAnswer, SessionId, SessionState, StopReason, Update, Value,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

fn recording(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recordings/fake")
        .join(name)
}

/// A connection to `replay` running in this process, what it streams, and how the replay ended.
async fn replayed(
    replay: Replay,
) -> (
    Connection,
    mpsc::UnboundedReceiver<Event>,
    JoinHandle<Result<(), ReplayError>>,
) {
    let (client, agent) = tokio::io::duplex(64 * 1024);
    let (agent_reader, agent_writer) = tokio::io::split(agent);
    let played = tokio::spawn(async move { replay.serve(agent_reader, agent_writer).await });
    let (client_reader, client_writer) = tokio::io::split(client);
    let (events, received) = mpsc::unbounded_channel();
    let connection = Connection::connect(client_reader, client_writer, move |event| {
        let _ = events.send(event);
    })
    .await
    .unwrap();
    (connection, received, played)
}

fn drain(received: &mut mpsc::UnboundedReceiver<Event>) -> Vec<Update> {
    std::iter::from_fn(|| received.try_recv().ok().map(|event| event.update)).collect()
}

fn said(updates: &[Update]) -> String {
    updates
        .iter()
        .filter_map(|update| match update {
            Update::Message(MessageChunk {
                role: MessageRole::Agent,
                text,
                ..
            }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_hello_recording_replays_through_a_connection() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("hello.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    assert_eq!(
        connection.prompt_text(&session, "hello").await.unwrap(),
        StopReason::EndTurn
    );
    let updates = drain(&mut received);
    assert_eq!(said(&updates), "Hello, world");
    assert_eq!(
        updates
            .iter()
            .filter(|update| matches!(update, Update::ToolCall(_)))
            .count(),
        2
    );
    assert_eq!(
        updates
            .iter()
            .filter(|update| matches!(update, Update::Plan { .. }))
            .count(),
        2
    );
    // The recorded permission request was cancelled: so is it here.
    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "permission"), async {
        let id = loop {
            if let Update::PermissionRequested(request) = received.recv().await.unwrap().update {
                break request.id;
            }
        };
        connection.answer_permission(id, PermissionAnswer::Cancelled).unwrap();
    });
    assert_eq!(stop.unwrap(), StopReason::EndTurn);
    assert_eq!(said(&drain(&mut received)), "cancelled");

    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

/// A prompt with an image and a resource link, recorded against `fake-agent --image`: the same
/// blocks go out (the image's bytes as base64), and the agent says what it received.
#[tokio::test]
async fn the_prompt_content_recording_replays_through_a_connection() {
    use base64::Engine as _;
    use gargouille_model::agent::PromptContent;

    let (connection, mut received, played) =
        replayed(Replay::from_file(&recording("prompt-content.jsonl")).unwrap()).await;
    assert!(connection.report().prompt.image);
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();
    // The recorded image: a PNG of one pixel.
    let dot = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP438AAAAQBAYDFKhhdAAAAAElFTkSuQmCC")
        .unwrap();
    let prompt = [
        PromptContent::Text("content".into()),
        PromptContent::Image {
            data: dot.into(),
            mime_type: "image/png".into(),
            uri: None,
        },
        PromptContent::ResourceLink {
            uri: "https://github.com/acme/widget/issues/12".into(),
            name: "acme/widget#12".into(),
            mime_type: None,
            title: None,
            description: None,
            size: None,
        },
    ];

    assert_eq!(connection.prompt(&session, &prompt).await.unwrap(), StopReason::EndTurn);
    let said: serde_json::Value = serde_json::from_str(&said(&drain(&mut received))).unwrap();
    assert_eq!(said[1]["data"]["bytes"], 69);
    assert_eq!(said[2]["name"], "acme/widget#12");

    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

/// A session opened by another process, resumed: `session/resume` as recorded, never
/// `session/load`, and the session goes on; stopping closes it.
#[tokio::test]
async fn the_resume_recording_replays_through_a_connection() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("resume.jsonl")).unwrap()).await;
    assert!(connection.report().sessions.resume && !connection.report().sessions.load);
    let session = SessionId("fake-1526903-0".into());

    connection
        .resume_session(&session, &std::env::temp_dir(), &SessionSetup::default())
        .await
        .unwrap();

    assert_eq!(
        connection.prompt_text(&session, "setup").await.unwrap(),
        StopReason::EndTurn
    );
    assert_eq!(
        said(&drain(&mut received)),
        "system prompt: none; directories: []; resumes: 1"
    );
    assert_eq!(
        connection.prompt_text(&session, "hello").await.unwrap(),
        StopReason::EndTurn
    );
    assert_eq!(said(&drain(&mut received)), "Hello, world");
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

#[tokio::test]
async fn the_session_state_recording_replays_through_a_connection() {
    let (connection, mut received, played) =
        replayed(Replay::from_file(&recording("session-state.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();
    let current = |updates: &[Update]| match updates {
        [Update::ConfigOptions(options)] => options
            .iter()
            .map(|option| (option.id.clone(), option.current()))
            .collect::<Vec<_>>(),
        other => panic!("not config options: {other:?}"),
    };
    let id = |value: &str| ConfigValue::Id(value.into());
    assert_eq!(
        current(&drain(&mut received)),
        [
            ("model".to_owned(), id("fast")),
            ("effort".to_owned(), id("low")),
            ("fast".to_owned(), ConfigValue::Boolean(false))
        ]
    );

    connection.prompt_text(&session, "hello").await.unwrap();
    let updates = drain(&mut received);
    assert_eq!(said(&updates), "Hello, world");
    assert_eq!(
        updates
            .iter()
            .filter(|update| matches!(update, Update::Plan { id, .. } if id == "plan-1"))
            .count(),
        2
    );

    connection.prompt_text(&session, "commands").await.unwrap();
    let commands: Vec<Vec<Command>> = drain(&mut received)
        .into_iter()
        .filter_map(|update| match update {
            Update::Commands(commands) => Some(commands),
            _ => None,
        })
        .collect();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[1][0].input_hint.as_deref(), Some("what to say"));

    connection.prompt_text(&session, "usage").await.unwrap();
    assert!(drain(&mut received).contains(&Update::Usage {
        used: 53_000,
        size: 200_000,
        cost: Patch::Set(Cost {
            amount: 0.045,
            currency: "USD".into()
        }),
    }));

    // As recorded with `:set`: what is sent is what the recorder sent.
    connection
        .set_config_option(&session, "model", id("smart"))
        .await
        .unwrap();
    connection
        .set_config_option(&session, "effort", id("high"))
        .await
        .unwrap();
    connection
        .set_config_option(&session, "fast", ConfigValue::Boolean(true))
        .await
        .unwrap();
    drain(&mut received);
    assert_eq!(
        connection
            .config_options(&session)
            .iter()
            .map(|option| option.current())
            .collect::<Vec<_>>(),
        [id("smart"), id("high"), ConfigValue::Boolean(true)]
    );

    // A command is a prompt.
    connection.prompt_text(&session, "/echo hi there").await.unwrap();
    assert_eq!(said(&drain(&mut received)), "hi there");

    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

/// The first request `received` asks.
async fn asked(received: &mut mpsc::UnboundedReceiver<Event>) -> Update {
    loop {
        let update = received.recv().await.unwrap().update;
        if matches!(update, Update::PermissionRequested(_) | Update::QuestionAsked(_)) {
            return update;
        }
    }
}

#[tokio::test]
async fn a_recorded_permission_replays_when_answered_as_recorded() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("permission.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "permission"), async {
        let Update::PermissionRequested(request) = asked(&mut received).await else {
            panic!("not a permission request");
        };
        assert_eq!(request.options.len(), 4);
        assert_eq!(
            request.tool_call.as_ref().unwrap().raw_input.as_deref(),
            Some(r#"{"path":"/project/README.md"}"#)
        );
        connection
            .answer_permission(request.id, PermissionAnswer::Selected("allow".into()))
            .unwrap();
    });

    assert_eq!(stop.unwrap(), StopReason::EndTurn);
    assert_eq!(said(&drain(&mut received)), "selected allow");
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_recorded_question_replays_when_answered_as_recorded() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("question.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "question"), async {
        let Update::QuestionAsked(question) = asked(&mut received).await else {
            panic!("not a question");
        };
        let text = |text: &str| Value::Text(text.into());
        let answer = [
            ("name", text("Ada")),
            ("email", text("ada@example.com")),
            ("birthday", text("1815-12-10")),
            ("age", Value::Integer(36)),
            ("ratio", Value::Number(0.5)),
            ("tea", Value::Boolean(false)),
            ("colour", text("green")),
            ("size", text("l")),
            ("days", Value::Choices(vec!["mon".into(), "wed".into()])),
            ("tools", Value::Choices(vec!["git".into(), "cargo".into()])),
        ];
        let answer = answer.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
        connection
            .answer_question(question.id, QuestionAnswer::Accept(answer))
            .unwrap();
    });

    assert_eq!(stop.unwrap(), StopReason::EndTurn);
    assert!(said(&drain(&mut received)).starts_with("accepted {"));
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_recorded_question_answered_otherwise_fails_the_replay() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("question.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let (_stop, ()) = tokio::join!(connection.prompt_text(&session, "question"), async {
        let Update::QuestionAsked(question) = asked(&mut received).await else {
            panic!("not a question");
        };
        connection
            .answer_question(question.id, QuestionAnswer::Decline)
            .unwrap();
    });

    let error = played.await.unwrap().unwrap_err();
    assert!(
        error
            .to_string()
            .contains(r#"/result/action: expected "accept", got "decline""#),
        "{error}"
    );
}

#[tokio::test]
async fn the_cancel_recording_replays_through_a_connection() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("cancel.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "wait"), async {
        tokio::task::yield_now().await;
        connection.cancel(&session).unwrap();
    });

    assert_eq!(stop.unwrap(), StopReason::Cancelled);
    let updates = drain(&mut received);
    assert_eq!(said(&updates), "late");
    assert_eq!(
        updates.last(),
        Some(&Update::State(SessionState::Idle {
            stop_reason: StopReason::Cancelled,
            error: None,
        }))
    );
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

#[tokio::test]
async fn another_prompt_than_recorded_fails_with_the_difference() {
    let (connection, _received, played) = replayed(Replay::from_file(&recording("hello.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let result = connection.prompt_text(&session, "goodbye").await;

    // The replay closed the connection.
    assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
    let error = played.await.unwrap().unwrap_err();
    assert!(matches!(error, ReplayError::Mismatch(_)), "{error:?}");
    let shown = error.to_string();
    assert!(
        shown.contains(r#"at /params/prompt/0/text: expected "hello", got "goodbye""#),
        "{shown}"
    );
    assert!(shown.contains("recording line 6"), "{shown}");
    assert!(
        shown.contains("expected:\n{") && shown.contains("actual:\n{"),
        "{shown}"
    );
}

#[tokio::test]
async fn a_client_hanging_up_early_names_what_was_expected() {
    let (connection, _received, played) = replayed(Replay::from_file(&recording("hello.jsonl")).unwrap()).await;

    connection.stop().await.unwrap();

    let error = played.await.unwrap().unwrap_err();
    assert!(matches!(error, ReplayError::HungUp { line: 4, .. }), "{error:?}");
    assert!(error.to_string().contains("session/new"), "{error}");
}

#[tokio::test]
async fn the_recorded_pace_is_followed_on_request() {
    let mut recording = Recording::parse(&std::fs::read_to_string(recording("hello.jsonl")).unwrap()).unwrap();
    // The answer to the first prompt comes 200 ms after it.
    let prompt = recording
        .lines
        .iter()
        .position(|line| line.message["method"] == "session/prompt")
        .unwrap();
    let base = recording.lines[prompt].ms;
    for line in &mut recording.lines[prompt + 1..] {
        line.ms = base + 200;
    }
    let (connection, _received, _played) = replayed(Replay::new(recording).pace(Pace::Recorded)).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let start = tokio::time::Instant::now();
    connection.prompt_text(&session, "hello").await.unwrap();

    assert!(start.elapsed() >= Duration::from_millis(200), "{:?}", start.elapsed());
}

// ----- fake-agent --replay -----

fn replaying(name: &str) -> gargouille_sandbox::Command {
    gargouille_sandbox::Command {
        program: env!("CARGO_BIN_EXE_fake-agent").into(),
        args: vec!["--replay".into(), recording(name).display().to_string()],
        ..gargouille_sandbox::Command::default()
    }
}

#[tokio::test]
async fn fake_agent_replays_a_recording() {
    let (events, mut received) = mpsc::unbounded_channel();
    let folder = std::env::temp_dir();
    let connection = here::start(&replaying("hello.jsonl"), &folder, move |event| {
        let _ = events.send(event);
    })
    .await
    .unwrap();
    let session = connection.new_session(&folder).await.unwrap();

    assert_eq!(
        connection.prompt_text(&session, "hello").await.unwrap(),
        StopReason::EndTurn
    );
    assert_eq!(said(&drain(&mut received)), "Hello, world");
    connection.stop().await.unwrap();
}

#[tokio::test]
async fn fake_agent_stops_at_a_difference() {
    let folder = std::env::temp_dir();
    let connection = here::start(&replaying("hello.jsonl"), &folder, |_| {}).await.unwrap();
    let session = connection.new_session(&folder).await.unwrap();

    let result = connection.prompt_text(&session, "goodbye").await;

    // The replay exits with the difference on its standard error: told as a crash.
    assert!(
        matches!(&result, Err(Error::Failure(AgentFailure::Crashed { stderr, .. })) if stderr.contains("got \"goodbye\"")),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_recorded_session_with_sub_agents_replays_each_session_apart() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("subagents.jsonl")).unwrap()).await;
    let parent = connection.new_session(&std::env::temp_dir()).await.unwrap();
    let child = SessionId(format!("{parent}-child"));

    assert_eq!(
        connection.prompt_text(&parent, "subagents").await.unwrap(),
        StopReason::EndTurn
    );
    let events: Vec<Event> = std::iter::from_fn(|| received.try_recv().ok()).collect();
    let on = |session: &SessionId| -> Vec<Update> {
        events
            .iter()
            .filter(|event| event.session.as_ref() == Some(session))
            .map(|event| event.update.clone())
            .collect()
    };
    assert_eq!(said(&on(&parent)), "Delegated");
    assert_eq!(said(&on(&child)), "Looking closer");
    assert!(on(&parent).iter().any(|update| matches!(update,
        Update::Subagent(announced) if announced.child == child && announced.title == Patch::Set("Test investigator".into()))));
    assert!(
        on(&child)
            .iter()
            .any(|update| matches!(update, Update::SessionMessageChunk { id, .. } if id == "from-parent"))
    );

    // The child's requests, answered as recorded.
    let (stop, ()) = tokio::join!(connection.prompt_text(&parent, "subagent-ask"), async {
        let Update::PermissionRequested(request) = asked(&mut received).await else {
            panic!("not a permission request");
        };
        assert_eq!(request.session, child);
        connection
            .answer_permission(request.id, PermissionAnswer::Selected("allow".into()))
            .unwrap();
        let Update::QuestionAsked(question) = asked(&mut received).await else {
            panic!("not a question");
        };
        assert_eq!(question.session.as_ref(), Some(&child));
        connection
            .answer_question(question.id, QuestionAnswer::Decline)
            .unwrap();
    });
    assert_eq!(stop.unwrap(), StopReason::EndTurn);
    assert_eq!(
        said(&drain(&mut received)),
        "child permission selected allow, question declined"
    );
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

/// A session recorded with the fake agent speaking v2: messages, a tool call created and patched,
/// a plan, a permission allowed, the agent's states. The client asks for v2 and is answered 2.
#[tokio::test]
async fn a_v2_recording_replays_through_the_v2_adapter() {
    let (connection, mut received, played) = replayed(Replay::from_file(&recording("v2.jsonl")).unwrap()).await;
    assert_eq!(connection.report().protocol_version, 2);
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    assert_eq!(
        connection.prompt_text(&session, "hello").await.unwrap(),
        StopReason::EndTurn
    );
    let updates = drain(&mut received);
    assert_eq!(said(&updates), "Hello, world");
    assert_eq!(updates.first(), Some(&Update::State(SessionState::Running)));
    assert_eq!(
        updates.last(),
        Some(&Update::State(SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        }))
    );
    // The echo of the prompt is the client's own: not given on.
    assert!(!updates.iter().any(|update| matches!(
        update,
        Update::Message(MessageChunk {
            role: MessageRole::User,
            ..
        })
    )));
    assert_eq!(
        updates
            .iter()
            .filter(|update| matches!(update, Update::ToolCall(_)))
            .count(),
        2
    );

    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "permission"), async {
        let Update::PermissionRequested(request) = asked(&mut received).await else {
            panic!("not a permission request");
        };
        assert_eq!(request.title.as_deref(), Some("Edit README.md"));
        connection
            .answer_permission(request.id, PermissionAnswer::Selected("allow".into()))
            .unwrap();
    });
    assert_eq!(stop.unwrap(), StopReason::EndTurn);
    assert_eq!(said(&drain(&mut received)), "selected allow");
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

/// The next updates until (and with) the first `until` matches; a few seconds at most.
async fn until(received: &mut mpsc::UnboundedReceiver<Event>, until: impl Fn(&Update) -> bool) -> Vec<Update> {
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), received.recv())
            .await
            .expect("an update in time")
            .expect("the connection lives");
        let done = until(&event.update);
        seen.push(event.update);
        if done {
            return seen;
        }
    }
}

/// A session recorded with the fake agent speaking v2, with background work (`fake-agent
/// --protocol 2 --close`): a tool call and a terminal listed, each cancelled on its own and
/// confirmed by the agent, a turn cancelled while background work runs (only its foreground tool
/// call marked), and the session closed with work listed (what was listed told stopped).
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one recorded session, step by step")]
async fn a_v2_recording_with_background_work_replays_through_a_connection() {
    use gargouille_model::agent::{BackgroundWork, ExitStatus, TerminalUpdate, ToolCall, ToolStatus};

    let (connection, mut received, played) = replayed(Replay::from_file(&recording("background.jsonl")).unwrap()).await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();
    let listed = |items: &[BackgroundWork]| Update::Background(Some(items.to_vec()));
    let tool = |id: &str| BackgroundWork::ToolCall(id.into());
    let terminal = |id: &str| BackgroundWork::Terminal(id.into());
    let status = |update: &Update, id: &str| match update {
        Update::ToolCall(ToolCall { id: call, status, .. }) if call == id => *status,
        _ => None,
    };

    assert_eq!(
        connection.prompt_text(&session, "background-tool").await.unwrap(),
        StopReason::EndTurn
    );
    assert!(drain(&mut received).contains(&listed(&[tool("watch-1")])));
    connection.prompt_text(&session, "background-terminal").await.unwrap();
    let told = drain(&mut received);
    let output: Vec<u8> = told
        .iter()
        .filter_map(|update| match update {
            Update::TerminalOutput { data, .. } => Some(data.as_bytes().to_vec()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(output, "ready ☕\r\n".as_bytes());
    assert!(told.contains(&listed(&[tool("watch-1"), terminal("term-2")])));

    // Accepted, then confirmed by the agent.
    connection.cancel_tool_call(&session, "watch-1").await.unwrap();
    let told = until(&mut received, |update| update == &listed(&[terminal("term-2")])).await;
    assert!(
        told.iter()
            .any(|update| status(update, "watch-1") == Some(ToolStatus::Cancelled))
    );
    connection.cancel_terminal(&session, "term-2").await.unwrap();
    let told = until(&mut received, |update| update == &listed(&[])).await;
    assert!(told.iter().any(|update| matches!(
        update,
        Update::Terminal(TerminalUpdate { exit: Patch::Set(ExitStatus { signal: Some(signal), .. }), .. }) if signal == "SIGTERM"
    )));

    // A turn cancelled: its foreground tool call marked, not the listed work.
    let (stop, marked) = tokio::join!(connection.prompt_text(&session, "background-wait"), async {
        until(&mut received, |update| status(update, "fg-3").is_some()).await;
        connection.cancel(&session).unwrap();
        drain(&mut received)
    });
    assert_eq!(stop.unwrap(), StopReason::Cancelled);
    let cancelled: Vec<&str> = marked
        .iter()
        .filter_map(|update| match update {
            Update::ToolCall(ToolCall {
                id,
                status: Some(ToolStatus::Cancelled),
                ..
            }) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cancelled, ["fg-3"]);

    // Closed with work listed: told stopped, the tool call showing a listed terminal too.
    connection.prompt_text(&session, "background-terminal").await.unwrap();
    drain(&mut received);
    connection.close_session(&session).await.unwrap();
    let stopped = drain(&mut received);
    for id in ["watch-3", "bash-3"] {
        assert!(
            stopped
                .iter()
                .any(|update| status(update, id) == Some(ToolStatus::Cancelled)),
            "{id}: {stopped:?}"
        );
    }
    for id in ["term-3", "term-4"] {
        assert!(stopped.iter().any(|update| matches!(update, Update::Terminal(TerminalUpdate { id: terminal, exit: Patch::Set(_), .. }) if terminal == id)), "{id}");
    }
    assert_eq!(stopped.last(), Some(&listed(&[])));
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}

/// A session recorded with the fake agent speaking v2, telling its sign-in state and LLM providers
/// (`fake-agent --protocol 2 --auth-status … --auth-status-update … --providers …`): both asked
/// right after `initialize`, then a change of the state told during a turn.
#[tokio::test]
async fn a_recorded_sign_in_state_and_providers_replay_through_a_connection() {
    use gargouille_model::agent::{Account, AgentProvider, ProviderForm, ProviderRoute, SignInState, SignInStatus};

    let (connection, mut received, played) = replayed(Replay::from_file(&recording("sign-in.jsonl")).unwrap()).await;
    assert_eq!(
        connection.report().sign_in_status,
        Some(SignInStatus {
            state: SignInState::Authenticated,
            accounts: vec![Account {
                label: "Fake subscription".into(),
                description: Some("Signed in from the fake agent".into()),
                name: None,
                email: None,
                organisation: None,
                active: Some(true),
            }],
        })
    );
    assert_eq!(
        connection.report().providers,
        Some(vec![AgentProvider {
            id: "main".into(),
            forms: vec![ProviderForm::Anthropic, ProviderForm::Bedrock],
            required: true,
            current: Some(ProviderRoute {
                form: ProviderForm::Anthropic,
                base_url: "https://api.anthropic.com".into(),
            }),
        }])
    );
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    assert_eq!(
        connection.prompt_text(&session, "sign-in-changed").await.unwrap(),
        StopReason::EndTurn
    );
    let updates = drain(&mut received);
    assert!(
        updates.contains(&Update::SignInStatus(SignInStatus {
            state: SignInState::Unauthenticated,
            accounts: Vec::new(),
        })),
        "{updates:?}"
    );
    assert_eq!(said(&updates), "told");
    connection.stop().await.unwrap();
    played.await.unwrap().unwrap();
}
