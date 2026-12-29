//! A connection against the fake agent: in-process through a pipe, and as a process.

#[path = "support/here.rs"]
mod here;

#[path = "../src/bin/fake-agent/agent.rs"]
mod fake;

/// Whether the fake agent speaks v2 too (else v1 only: the client falls back to v1); the suite of `agent_v2.rs` speaks it.
#[allow(dead_code, reason = "included by the v2 suite, which has its own")]
const OVER_V2: bool = false;

use std::sync::{Arc, Mutex};

use gargouille_agent::{Connection, Error};
use gargouille_model::agent::{
    AgentFailure, AgentInfo, Event, MessageChunk, MessageRole, Plan, PlanEntry, PlanPriority, PlanStatus, SessionId,
    SessionState, SignInKind, StopReason, ToolCall, ToolKind, ToolStatus, TurnError, Update,
};
use gargouille_sandbox::Command;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// A connection to the fake agent running in this process, and what it streams.
async fn in_process(options: fake::Options) -> (gargouille_agent::Result<Connection>, mpsc::UnboundedReceiver<Event>) {
    let (client, agent) = tokio::io::duplex(64 * 1024);
    let (agent_reader, agent_writer) = tokio::io::split(agent);
    tokio::spawn(fake::serve(
        agent_reader,
        agent_writer,
        options.speaking_v2(crate::OVER_V2),
    ));
    let (client_reader, client_writer) = tokio::io::split(client);
    let (events, received) = mpsc::unbounded_channel();
    let connection = Connection::connect(client_reader, client_writer, move |event| {
        let _ = events.send(event);
    })
    .await;
    (connection, received)
}

async fn connected() -> (Connection, mpsc::UnboundedReceiver<Event>) {
    let (connection, received) = in_process(fake::Options::default()).await;
    (connection.unwrap(), received)
}

/// Whether the suite runs over ACP v2: a test of what v1 alone does returns at once.
fn over_v2() -> bool {
    crate::OVER_V2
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

fn agent_says(text: &str) -> Update {
    Update::Message(MessageChunk {
        role: MessageRole::Agent,
        id: Some("msg-1".into()),
        text: text.into(),
        replaces: false,
    })
}

fn plan(status: PlanStatus) -> Update {
    Update::Plan {
        id: "plan-1".into(),
        plan: Plan::Items(vec![PlanEntry {
            content: "Read the issue".into(),
            priority: PlanPriority::High,
            status,
        }]),
    }
}

fn idle(stop_reason: StopReason) -> Update {
    Update::State(SessionState::Idle {
        stop_reason,
        error: None,
    })
}

#[tokio::test]
async fn a_prompt_streams_its_updates_between_running_and_idle() {
    let (connection, mut received) = connected().await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let stop = connection.prompt_text(&session, "hello").await.unwrap();

    assert_eq!(stop, StopReason::EndTurn);
    // Every update arrived before the turn ended.
    let events: Vec<Event> = std::iter::from_fn(|| received.try_recv().ok()).collect();
    assert!(events.iter().all(|event| event.session.as_ref() == Some(&session)));
    let updates: Vec<Update> = events.into_iter().map(|event| event.update).collect();
    assert_eq!(
        updates,
        [
            Update::State(SessionState::Running),
            agent_says("Hello, "),
            agent_says("world"),
            plan(PlanStatus::InProgress),
            Update::ToolCall(ToolCall {
                id: "call-1".into(),
                title: Some("Read the issue".into()),
                kind: Some(ToolKind::Read),
                status: Some(ToolStatus::InProgress),
                content: Some(Vec::new()),
                locations: Some(Vec::new()),
                raw_input: None,
                capabilities: None,
                appended: Vec::new(),
            }),
            Update::ToolCall(ToolCall {
                id: "call-1".into(),
                status: Some(ToolStatus::Completed),
                ..ToolCall::default()
            }),
            plan(PlanStatus::Completed),
            idle(StopReason::EndTurn),
        ]
    );
}

#[tokio::test]
async fn a_failed_prompt_ends_the_turn_with_an_error() {
    let (connection, mut received) = connected().await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let result = connection.prompt_text(&session, "fail").await;

    assert!(
        matches!(
            result,
            Err(Error::Failure(AgentFailure::Other { code: Some(-32603), .. }))
        ),
        "{result:?}"
    );
    // With what failed: the agent's error answer (v1), or its idle state's error (v2).
    let updates = drain(&mut received);
    assert!(
        matches!(
            &updates[..],
            [
                Update::State(SessionState::Running),
                Update::State(SessionState::Idle {
                    stop_reason: StopReason::Error,
                    error: Some(TurnError { code: -32603, .. }),
                }),
            ]
        ),
        "{updates:?}"
    );
}

#[tokio::test]
async fn cancelling_a_turn_ends_it_as_cancelled() {
    let (connection, mut received) = connected().await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let (stop, ()) = tokio::join!(connection.prompt_text(&session, "wait"), async {
        // After the prompt went out: the agent may or may not be waiting yet, either is a turn.
        tokio::task::yield_now().await;
        connection.cancel(&session).unwrap();
    });

    assert_eq!(stop.unwrap(), StopReason::Cancelled);
    // What the agent sent after the cancel still arrived.
    let updates = drain(&mut received);
    assert_eq!(said(&updates), "late");
    assert_eq!(updates.last(), Some(&idle(StopReason::Cancelled)));
}

#[tokio::test]
async fn an_unknown_update_is_other_and_the_session_goes_on() {
    let (connection, mut received) = connected().await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    connection.prompt_text(&session, "future").await.unwrap();

    let updates = drain(&mut received);
    assert_eq!(updates[1], Update::Other);
    assert_eq!(said(&updates), "still here");
}

#[tokio::test]
async fn the_agent_learns_who_the_client_is_and_what_it_takes_only() {
    let (connection, mut received) = connected().await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    connection.prompt_text(&session, "client").await.unwrap();

    let said = said(&drain(&mut received));
    let (info, capabilities) = said.split_once('\n').unwrap();
    assert_eq!(info, format!("gargouille {} Gargouille", env!("CARGO_PKG_VERSION")));
    let capabilities: serde_json::Value = serde_json::from_str(capabilities).unwrap();
    assert_eq!(capabilities["plan"], serde_json::json!({}));
    assert_eq!(capabilities["subagents"], serde_json::json!({}));
    // Forms, no URL questions.
    assert_eq!(capabilities["elicitation"], serde_json::json!({ "form": {} }));
    // Notices, compactions, boolean config options; nothing else of a session.
    assert_eq!(
        capabilities["session"],
        serde_json::json!({ "notices": {}, "compaction": {}, "configOptions": { "boolean": {} } })
    );
    for (name, value) in capabilities.as_object().unwrap() {
        assert!(
            ["plan", "subagents", "elicitation", "session"].contains(&name.as_str()) || !advertised(value),
            "{name} is advertised: {value}"
        );
    }
}

/// A capability is advertised by `true`, or by an object present: `{}`, or one with a capability
/// advertised (`fs`, `auth` group flags).
fn advertised(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(flag) => *flag,
        serde_json::Value::Object(fields) => fields.is_empty() || fields.values().any(advertised),
        _ => false,
    }
}

/// An agent answering `initialize` with `version`, by hand, in a shape both versions read.
async fn agent_answering_version(version: u16) -> gargouille_agent::Result<Connection> {
    let (client, agent) = tokio::io::duplex(64 * 1024);
    let (agent_reader, mut agent_writer) = tokio::io::split(agent);
    tokio::spawn(async move {
        let mut lines = BufReader::new(agent_reader).lines();
        let request: serde_json::Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(request["method"], "initialize");
        let response = serde_json::json!({
            "jsonrpc": "2.0",
            "id": request["id"],
            "result": {
                "protocolVersion": version,
                "agentCapabilities": {},
                "info": { "name": "future", "version": "9" },
                "capabilities": {},
            },
        });
        agent_writer
            .write_all(format!("{response}\n").as_bytes())
            .await
            .unwrap();
        // Holds the pipe open: the client ends the connection.
        while let Ok(Some(_)) = lines.next_line().await {}
    });
    let (client_reader, client_writer) = tokio::io::split(client);
    Connection::connect(client_reader, client_writer, |_| {}).await
}

#[tokio::test]
async fn another_protocol_version_is_refused() {
    // Gargouille asks for 2: an answer of 1 or 2 is spoken (see `agent_v2.rs`), any other refused.
    for version in [0, 3] {
        let error = agent_answering_version(version).await.unwrap_err();

        assert!(
            matches!(error, Error::Failure(AgentFailure::UnsupportedVersion { .. })),
            "{version}: {error:?}"
        );
    }
}

#[tokio::test]
async fn stopping_closes_the_sessions_of_an_agent_that_can() {
    let closed = Arc::new(Mutex::new(Vec::new()));
    let (connection, _received) = in_process(fake::Options {
        closed: Some(Arc::clone(&closed)),
        ..fake::Options::default()
    })
    .await;
    let connection = connection.unwrap();
    assert!(connection.report().sessions.close);
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    connection.stop().await.unwrap();

    assert_eq!(*closed.lock().unwrap(), std::slice::from_ref(&session.0));
    assert!(matches!(
        connection.prompt_text(&session, "hello").await,
        Err(Error::Stopped)
    ));
}

// ----- what the agent says about itself, signing in, failures -----

/// A file that does not exist yet, removed when dropped: where the fake agent keeps its sign-in.
struct SignInFile(std::path::PathBuf);

impl SignInFile {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        Self(std::env::temp_dir().join(format!(
            "gargouille-agent-sign-in-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )))
    }
}

impl Drop for SignInFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn signed_out(file: &SignInFile, logout: bool) -> Connection {
    let (connection, _received) = in_process(fake::Options {
        sign_in: Some(file.0.clone()),
        logout,
        ..fake::Options::default()
    })
    .await;
    connection.unwrap()
}

fn sign_in_required(result: gargouille_agent::Result<SessionId>) -> Vec<String> {
    match result {
        Err(Error::Failure(AgentFailure::SignInRequired { methods })) => {
            methods.into_iter().map(|method| method.id).collect()
        }
        other => panic!("not a sign-in required: {other:?}"),
    }
}

#[tokio::test]
async fn the_report_says_who_the_agent_is_and_what_it_can_do() {
    let file = SignInFile::new();
    let connection = signed_out(&file, true).await;

    let report = connection.report();

    assert_eq!(
        report.info,
        Some(AgentInfo {
            name: "fake-agent".into(),
            title: Some("Fake agent".into()),
            version: env!("CARGO_PKG_VERSION").into(),
        })
    );
    assert!(report.sign_out);
    assert!(!report.prompt.image);
    if over_v2() {
        assert_eq!(report.protocol_version, 2);
        // Closing, resuming and listing come with sessions.
        assert!(report.sessions.close && report.sessions.resume && report.sessions.list);
    } else {
        assert_eq!(report.protocol_version, 1);
        assert!(!report.sessions.close && !report.sessions.resume);
    }
    let methods: Vec<_> = report
        .sign_in
        .iter()
        .map(|method| {
            (
                method.id.as_str(),
                method.name.as_str(),
                method.description.as_deref(),
                &method.kind,
            )
        })
        .collect();
    assert_eq!(
        methods,
        [
            (
                fake::SIGN_IN_AGENT,
                "Fake login",
                Some("In the agent"),
                &SignInKind::Agent
            ),
            (
                fake::SIGN_IN_TERMINAL,
                "Fake terminal login",
                None,
                &SignInKind::Terminal {
                    args: vec!["--login".into()],
                    env: vec![("FAKE_LOGIN".into(), "1".into())],
                }
            ),
        ]
    );
}

#[tokio::test]
async fn a_session_needs_signing_in_then_works() {
    let file = SignInFile::new();
    let connection = signed_out(&file, false).await;
    let folder = std::env::temp_dir();

    assert_eq!(
        sign_in_required(connection.new_session(&folder).await),
        [fake::SIGN_IN_AGENT, fake::SIGN_IN_TERMINAL]
    );
    connection.sign_in(fake::SIGN_IN_AGENT).await.unwrap();

    let session = connection.new_session(&folder).await.unwrap();
    assert_eq!(
        connection.prompt_text(&session, "hello").await.unwrap(),
        StopReason::EndTurn
    );
}

#[tokio::test]
async fn a_terminal_sign_in_method_is_never_sent_to_the_agent() {
    let file = SignInFile::new();
    let connection = signed_out(&file, false).await;

    let result = connection.sign_in(fake::SIGN_IN_TERMINAL).await;

    assert!(
        matches!(&result, Err(Error::Failure(AgentFailure::Unsupported { what })) if what.contains("terminal")),
        "{result:?}"
    );
    // The fake agent signs in with any method it is sent: it was sent none.
    assert!(!file.0.exists());
    sign_in_required(connection.new_session(&std::env::temp_dir()).await);
    assert!(matches!(
        connection.sign_in("no-such-method").await,
        Err(Error::Failure(AgentFailure::Unsupported { .. }))
    ));
}

#[tokio::test]
async fn signing_out_only_when_the_agent_can() {
    let file = SignInFile::new();
    let connection = signed_out(&file, true).await;
    connection.sign_in(fake::SIGN_IN_AGENT).await.unwrap();
    connection.new_session(&std::env::temp_dir()).await.unwrap();

    connection.sign_out().await.unwrap();

    sign_in_required(connection.new_session(&std::env::temp_dir()).await);

    // Over v2, any sign-in method comes with signing out.
    if over_v2() {
        return;
    }
    let cannot = signed_out(&file, false).await;
    let result = cannot.sign_out().await;
    assert!(
        matches!(&result, Err(Error::Failure(AgentFailure::Unsupported { what })) if what == "signing out"),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_session_the_agent_does_not_know_is_told() {
    let (connection, _received) = connected().await;
    let session = SessionId("nobody-opened-this".into());

    let result = connection.prompt_text(&session, "hello").await;

    assert!(
        matches!(&result, Err(Error::Failure(AgentFailure::UnknownSession { session: unknown })) if *unknown == session),
        "{result:?}"
    );
}

// ----- the agent as a process -----

fn fake_agent() -> Command {
    let args = if crate::OVER_V2 {
        vec!["--protocol".to_owned(), "2".to_owned()]
    } else {
        Vec::new()
    };
    Command {
        program: env!("CARGO_BIN_EXE_fake-agent").into(),
        args,
        ..Command::default()
    }
}

/// The fake agent as a process, its process id and the id of the process it started.
async fn agent_with_a_child() -> (Connection, String, String) {
    let folder = std::env::temp_dir();
    let (events, mut received) = mpsc::unbounded_channel();
    let connection = here::start(&fake_agent(), &folder, move |event| {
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
    connection.prompt_text(&session, "pid").await.unwrap();
    let pid = said(&drain(&mut received));
    connection.prompt_text(&session, "spawn").await.unwrap();
    let child = said(&drain(&mut received));
    #[cfg(target_os = "linux")]
    assert!(!ended(&child), "the child runs");
    (connection, pid, child)
}

/// Whether the process ended. A zombie ended too: only its parent's wait is missing.
#[cfg(target_os = "linux")]
fn ended(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| matches!(rest.trim_start().chars().next(), Some('Z' | 'X')))
    })
}

/// Waits up to five seconds for the processes to end.
#[cfg(target_os = "linux")]
async fn all_ended(pids: &[&str]) -> bool {
    for _ in 0..250 {
        if pids.iter().all(|pid| ended(pid)) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn stopping_an_agent_ends_it_and_the_processes_it_started() {
    let (connection, pid, child) = agent_with_a_child().await;

    connection.stop().await.unwrap();

    assert!(matches!(
        connection.new_session(&std::env::temp_dir()).await,
        Err(Error::Stopped)
    ));
    #[cfg(target_os = "linux")]
    assert!(
        all_ended(&[&pid, &child]).await,
        "the agent {pid} and its child {child} ended"
    );
    #[cfg(not(target_os = "linux"))]
    let _ = (pid, child);
}

#[tokio::test]
async fn dropping_a_connection_ends_the_agent_and_the_processes_it_started() {
    let (connection, pid, child) = agent_with_a_child().await;

    drop(connection);

    #[cfg(target_os = "linux")]
    assert!(
        all_ended(&[&pid, &child]).await,
        "the agent {pid} and its child {child} ended"
    );
    #[cfg(not(target_os = "linux"))]
    let _ = (pid, child);
}

#[tokio::test]
async fn an_agent_exiting_mid_turn_crashed_with_the_end_of_its_stderr() {
    let folder = std::env::temp_dir();
    let (events, mut received) = mpsc::unbounded_channel();
    let connection = here::start(&fake_agent(), &folder, move |event| {
        let _ = events.send(event);
    })
    .await
    .unwrap();
    let session = connection.new_session(&folder).await.unwrap();

    let result = connection.prompt_text(&session, "crash").await;

    let Err(Error::Failure(AgentFailure::Crashed { status, stderr })) = result else {
        panic!("not a crash: {result:?}");
    };
    #[cfg(unix)]
    assert_eq!(status, "exit status: 3");
    #[cfg(not(unix))]
    assert!(status.contains('3'), "{status}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 40, "the last 40 lines: {stderr}");
    assert_eq!(lines.first(), Some(&"fake-agent: stderr line 11"));
    assert_eq!(lines.last(), Some(&"fake-agent: stderr line 50"));
    // Over v2 the agent tells the turn running: when it did before crashing, the turn failed.
    let updates = drain(&mut received);
    if !over_v2() || updates.contains(&Update::State(SessionState::Running)) {
        assert_eq!(updates.last(), Some(&idle(StopReason::Error)), "{updates:?}");
    }
    // Stopping what is left is fine.
    connection.stop().await.unwrap();
}

/// The crash read after everything the agent sent before it: over v2, the prompt's answer
/// (`{messageId}`) and `running`, then nothing but the end of its output. The turn ends all the
/// same, with the crash.
#[tokio::test]
async fn an_agent_exiting_after_answering_the_prompt_crashed_with_the_end_of_its_stderr() {
    let folder = std::env::temp_dir();
    let (events, mut received) = mpsc::unbounded_channel();
    let connection = here::start(&fake_agent(), &folder, move |event| {
        let _ = events.send(event);
    })
    .await
    .unwrap();
    let session = connection.new_session(&folder).await.unwrap();

    let mut seen = Vec::new();
    let turn = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(connection.prompt_text(&session, "crash-on-cancel"), async {
            // Read on the dispatch loop after the prompt's answer: the crash comes after it.
            while !said(&seen).contains("going down") {
                seen.push(received.recv().await.unwrap().update);
            }
            connection.cancel(&session).unwrap();
        })
    })
    .await;

    let (result, ()) = turn.expect("the turn ends when the agent crashes");
    let Err(Error::Failure(AgentFailure::Crashed { status, stderr })) = result else {
        panic!("not a crash: {result:?}");
    };
    #[cfg(unix)]
    assert_eq!(status, "exit status: 3");
    #[cfg(not(unix))]
    assert!(status.contains('3'), "{status}");
    assert_eq!(stderr.lines().last(), Some("fake-agent: stderr line 50"));
    seen.extend(drain(&mut received));
    assert_eq!(seen.last(), Some(&idle(StopReason::Error)), "{seen:?}");
    connection.stop().await.unwrap();
}

/// `stop` during a turn the agent never ends: the turn ends, `Idle` with an error when the
/// connection ended it.
#[tokio::test]
async fn stopping_mid_turn_ends_the_turn() {
    let (connection, mut received) = connected().await;
    let session = connection.new_session(&std::env::temp_dir()).await.unwrap();

    let mut seen = Vec::new();
    let turn = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(connection.prompt_text(&session, "wait"), async {
            while !seen.contains(&Update::State(SessionState::Running)) {
                seen.push(received.recv().await.unwrap().update);
            }
            connection.stop().await.unwrap();
        })
    })
    .await;

    let (result, ()) = turn.expect("the turn ends when the connection stops");
    if over_v2() {
        // `stop` closes the session (v2's baseline): its turn ends cancelled.
        assert_eq!(result.unwrap(), StopReason::Cancelled);
        return;
    }
    assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
    seen.extend(drain(&mut received));
    assert_eq!(seen.last(), Some(&idle(StopReason::Error)), "{seen:?}");
}

/// An agent asking a question before answering `initialize` (v1 allowed it; v2 forbids it, and
/// the SDK's negotiation reads the answer first): the connection fails, nothing is shown.
#[tokio::test]
async fn a_question_asked_while_initialising_fails_the_connection_unseen() {
    // The v2 fake never passes on what its v1 agent asks before `initialize` is answered.
    if over_v2() {
        return;
    }
    for at_initialize in [fake::AtInitialize::Ask, fake::AtInitialize::AskThenFail] {
        let options = fake::Options {
            at_initialize,
            ..fake::Options::default()
        };
        let (connection, mut received) = in_process(options).await;

        assert!(connection.is_err(), "{at_initialize:?}");
        assert_eq!(drain(&mut received), [], "{at_initialize:?}");
    }
}
