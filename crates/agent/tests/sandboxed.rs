//! An agent in a sandbox, whichever: a connection needs its process's streams and its end only.
//! The sandbox is the fake provider's, in memory: no process of this machine.

#[path = "../src/bin/fake-agent/agent.rs"]
#[allow(dead_code, reason = "the suites of the fake agent use the rest")]
mod fake;

use std::sync::Arc;

use gargouille_agent::{Connection, Error};
use gargouille_model::agent::{AgentFailure, Event, MessageChunk, MessageRole, StopReason, Update};
use gargouille_sandbox::fake::{FakeProvider, Program};
use gargouille_sandbox::{Command, Process, Sandbox, SandboxProvider as _, SandboxSpec};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;

/// A sandbox whose program `agent` is `program`, and that program running.
async fn running(program: Program) -> (Arc<dyn Sandbox>, Process) {
    let provider = FakeProvider::new([("agent".to_owned(), program)]);
    let sandbox = provider.create(&SandboxSpec::default()).await.unwrap();
    let process = sandbox.exec(Command::new("agent", ["--acp"])).await.unwrap();
    (sandbox, process)
}

/// The fake agent, speaking ACP v2, in the sandbox.
fn speaking() -> Program {
    Arc::new(|_, streams| {
        Box::pin(async move {
            let options = fake::Options::default().speaking_v2(true);
            let served = fake::serve(streams.stdin, streams.stdout, options).await;
            i32::from(served.is_err())
        })
    })
}

#[tokio::test]
async fn an_agent_works_wherever_its_process_runs() {
    let (sandbox, process) = running(speaking()).await;
    let (events, mut received) = mpsc::unbounded_channel();
    let connection = Connection::over(process, "agent".to_owned(), move |event: Event| {
        let _ = events.send(event.update);
    })
    .await
    .unwrap();

    let session = connection.new_session(sandbox.workdir()).await.unwrap();
    let stop = connection.prompt_text(&session, "hello").await.unwrap();

    assert_eq!(stop, StopReason::EndTurn);
    let mut said = String::new();
    while let Ok(update) = received.try_recv() {
        if let Update::Message(MessageChunk {
            role: MessageRole::Agent,
            text,
            ..
        }) = update
        {
            said.push_str(&text);
        }
    }
    assert_eq!(said, "Hello, world");
    connection.stop().await.unwrap();
    assert!(matches!(
        connection.new_session(sandbox.workdir()).await,
        Err(Error::Stopped)
    ));
}

#[tokio::test]
async fn an_agent_that_ends_at_once_crashed_as_its_sandbox_says() {
    let program: Program = Arc::new(|_, mut streams| {
        Box::pin(async move {
            streams.stderr.write_all(b"no model configured\n").await.unwrap();
            3
        })
    });
    let (_sandbox, process) = running(program).await;

    let failed = Connection::over(process, "agent".to_owned(), |_| {}).await;

    assert!(
        matches!(
            &failed,
            Err(Error::Failure(AgentFailure::Crashed { status, stderr }))
                if status == "exit status: 3" && stderr == "no model configured"
        ),
        "{failed:?}"
    );
}
