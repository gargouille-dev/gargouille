//! Stored sessions through the engine, against the fake agent as a process: the transcript
//! written and published, the system prompt, resuming after a restart, closing, deleting, listing
//! and importing the agent's sessions, and no agent left running.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::executor::block_on;
use gargouille_model::agent::{
    AgentDeletion, AgentFailure, Attachment, Entry, FirstMessage, MessageRole, SessionDraft, SessionKey, SessionStatus,
    SessionSummary, StartAction, StartOptions, StartSteps, StopReason, SystemPromptSent, ToolStatus, Transcript,
    Workplace,
};

use super::{TempDir, changes_from_now, start_with_fake_agent};
use crate::{Changed, Engine, Error};

/// Where the fake agent keeps its sessions, and appends the ids of its processes.
fn state(dir: &TempDir) -> String {
    dir.0.join("fake-state.json").display().to_string()
}

fn pid_file(dir: &TempDir) -> String {
    dir.0.join("fake-pids").display().to_string()
}

/// An engine whose fake agent keeps its sessions in `dir`, writes its pids there, with `flags`.
fn engine_in(dir: &TempDir, flags: &[&str]) -> Engine {
    let (state, pids) = (state(dir), pid_file(dir));
    let mut args = vec!["--state", state.as_str(), "--pid-file", pids.as_str()];
    args.extend_from_slice(flags);
    start_with_fake_agent(dir, &args)
}

fn start(engine: &Engine, dir: &TempDir, options: StartOptions) -> SessionKey {
    block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap()
}

fn with_prompt(prompt: &str) -> StartOptions {
    StartOptions {
        system_prompt: Some(prompt.into()),
        ..StartOptions::default()
    }
}

fn summary(engine: &Engine, key: SessionKey) -> SessionSummary {
    transcript(engine, key).summary
}

fn transcript(engine: &Engine, key: SessionKey) -> Transcript {
    block_on(engine.session(key)).unwrap().unwrap()
}

/// What the agent said to `prompt`, as the transcript keeps it: its last message.
fn said(engine: &Engine, key: SessionKey, prompt: &str) -> String {
    block_on(engine.prompt_text(key, prompt.into())).unwrap();
    transcript(engine, key)
        .entries
        .into_iter()
        .rev()
        .find_map(|entry| match entry.entry {
            Entry::Message {
                role: MessageRole::Agent,
                text,
                ..
            } => Some(text),
            _ => None,
        })
        .unwrap()
}

fn prompts(engine: &Engine, key: SessionKey) -> Vec<String> {
    serde_json::from_str(&said(engine, key, "prompts")).unwrap()
}

/// Whether process `pid` ended (a zombie did: only its parent's wait is missing). Not on Linux:
/// assumed.
fn process_ended(pid: &str) -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| matches!(rest.trim_start().chars().next(), Some('Z' | 'X')))
    })
}

/// Every fake agent started in `dir` ended (within 5 s); how many there were.
fn all_ended(dir: &TempDir) -> usize {
    let pids = std::fs::read_to_string(pid_file(dir)).unwrap_or_default();
    let pids: Vec<&str> = pids.lines().collect();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !pids.iter().all(|pid| process_ended(pid)) {
        assert!(std::time::Instant::now() < deadline, "an agent still runs: {pids:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    pids.len()
}

/// An agent answering ACP v2 (the version Gargouille asks for): its session runs end to end and
/// is stored as a v1 agent's, the agent's echo of the prompt not stored twice; resumed after a
/// restart, its process ended.
#[test]
fn a_v2_agents_session_is_stored_as_a_v1_agents() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--protocol", "2", "--resume"]);
    let key = start(&engine, &dir, StartOptions::default());
    block_on(engine.prompt_text(key, "hello".into())).unwrap();

    let entries: Vec<Entry> = transcript(&engine, key)
        .entries
        .into_iter()
        .map(|entry| entry.entry)
        .collect();
    assert_eq!(entries.len(), 4, "{entries:#?}");
    assert!(matches!(&entries[0], Entry::Message { role: MessageRole::User, text, .. } if text == "hello"));
    assert!(matches!(&entries[1], Entry::Message { role: MessageRole::Agent, text, .. } if text == "Hello, world"));
    assert!(matches!(&entries[2], Entry::Plan { id, .. } if id == "plan-1"));
    assert!(
        matches!(&entries[3], Entry::ToolCall(call) if call.id == "call-1" && call.status == Some(ToolStatus::Completed))
    );
    assert!(summary(&engine, key).unread, "the agent ended a turn");

    drop(engine);
    let engine = engine_in(&dir, &["--protocol", "2", "--resume"]);
    assert_eq!(summary(&engine, key).status, SessionStatus::Detached);
    block_on(engine.resume_session(key)).unwrap();
    assert_eq!(prompts(&engine, key), ["hello", "prompts"]);
    drop(engine);
    assert_eq!(all_ended(&dir), 2);
}

#[test]
fn a_session_and_its_transcript_are_stored_and_their_changes_published() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let mut changes = changes_from_now(&engine);
    let folder = dir.0.clone();

    let key = block_on(engine.start_session(
        "fake".into(),
        folder.clone(),
        StartOptions {
            about: Some(gargouille_model::agent::SessionAbout::Item(super::key(7))),
            ..StartOptions::default()
        },
    ))
    .unwrap();
    block_on(engine.prompt_text(key, "hello".into())).unwrap();

    let sessions = block_on(engine.sessions()).unwrap();
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!((session.key, session.agent.as_str()), (key, "fake"));
    assert_eq!(session.folder, folder);
    assert_eq!(session.status, SessionStatus::Open);
    assert_eq!(
        session.about,
        Some(gargouille_model::agent::SessionAbout::Item(super::key(7)))
    );
    assert!(session.unread, "the agent ended a turn");
    assert!(session.last_message_at.is_some());
    // In order: the prompt, the answer (one message from two chunks), the plan (replaced), the
    // tool call (patched).
    let entries: Vec<Entry> = transcript(&engine, key)
        .entries
        .into_iter()
        .map(|entry| entry.entry)
        .collect();
    assert_eq!(entries.len(), 4, "{entries:#?}");
    assert!(matches!(&entries[0], Entry::Message { role: MessageRole::User, text, .. } if text == "hello"));
    assert!(matches!(&entries[1], Entry::Message { role: MessageRole::Agent, text, .. } if text == "Hello, world"));
    assert!(matches!(&entries[2], Entry::Plan { id, .. } if id == "plan-1"));
    assert!(
        matches!(&entries[3], Entry::ToolCall(call) if call.id == "call-1" && call.status == Some(ToolStatus::Completed) && call.title.as_deref() == Some("Read the issue"))
    );

    // Published as the inbox's are: by session.
    let published: Vec<crate::Change> = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .collect();
    let about_it = |entity| {
        published
            .iter()
            .any(|change| change.entity == entity && change.key == key.0.to_string())
    };
    assert!(
        about_it(Changed::Session) && about_it(Changed::Transcript),
        "{published:?}"
    );

    // The user's own: read, renamed, done.
    block_on(engine.mark_session_read(key)).unwrap();
    block_on(engine.rename_session(key, Some("The bug".into()))).unwrap();
    block_on(engine.mark_session_done(key, true)).unwrap();
    let session = summary(&engine, key);
    assert!(!session.unread && session.done_at.is_some());
    assert_eq!(session.shown_title(), Some("The bug"));
    let published: Vec<crate::Change> = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .collect();
    assert_eq!(published.len(), 3, "{published:?}");
    assert!(published.iter().all(|change| change.entity == Changed::Session));
    assert!(matches!(
        block_on(engine.rename_session(SessionKey(i64::MAX), None)),
        Err(Error::UnknownSession(_))
    ));
    block_on(engine.close_session(key)).unwrap();
    assert_eq!(summary(&engine, key).status, SessionStatus::Closed);
}

#[test]
fn the_answer_to_a_permission_request_is_kept_in_the_transcript() {
    use gargouille_model::agent::{CloseReason, PermissionAnswer, Update};

    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let mut events = engine.agent_events();
    let key = start(&engine, &dir, StartOptions::default());

    let turn = engine.prompt_text(key, "permission".into());
    let request = loop {
        let event = events.blocking_recv().unwrap();
        if let Update::PermissionRequested(request) = std::sync::Arc::unwrap_or_clone(event.update) {
            assert_eq!(event.session, Some(key));
            break request;
        }
    };
    block_on(engine.answer_permission(request.id, PermissionAnswer::Selected("allow-always".into()))).unwrap();
    block_on(turn).unwrap();
    // The answer goes the way of everything the agent tells, before the request's close and the
    // agent's reply to it: written in that order.
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        match &*event.update {
            Update::RequestAnswered { id, answer } if *id == request.id => told.push(format!("answered {answer:?}")),
            Update::RequestClosed { id, why } if *id == request.id => told.push(format!("closed {why:?}")),
            Update::Message(chunk) if chunk.role == gargouille_model::agent::MessageRole::Agent => {
                told.push("said".into());
            }
            _ => {}
        }
    }
    told.dedup();
    assert_eq!(
        told,
        [
            r#"answered Permission(Selected("allow-always"))"#,
            "closed Answered",
            "said"
        ]
    );

    let entries: Vec<Entry> = transcript(&engine, key)
        .entries
        .into_iter()
        .map(|entry| entry.entry)
        .collect();
    assert!(
        entries.contains(&Entry::Permission {
            request,
            answer: Some(PermissionAnswer::Selected("allow-always".into())),
            closed: Some(CloseReason::Answered),
        }),
        "{entries:#?}"
    );
    block_on(engine.close_session(key)).unwrap();
}

#[test]
fn the_system_prompt_goes_with_the_session_when_the_agent_takes_one() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--system-prompt"]);
    let key = start(&engine, &dir, with_prompt("Be brief."));

    let expected = crate::agents::instructions::system_prompt(true, Some("Be brief."), None).unwrap();
    assert_eq!(
        said(&engine, key, "setup"),
        format!("system prompt: {expected}; directories: []; resumes: 0")
    );
    assert_eq!(prompts(&engine, key), ["setup", "prompts"]);
    let session = transcript(&engine, key);
    assert_eq!(session.system_prompt.as_deref(), Some(expected.as_str()));
    assert_eq!(session.summary.system_prompt_sent, Some(SystemPromptSent::Acp));
    block_on(engine.close_session(key)).unwrap();
}

#[test]
fn without_a_system_prompt_capability_it_goes_before_the_first_prompt_once_even_across_a_resume() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--resume"]);
    let key = start(&engine, &dir, with_prompt("Be brief."));
    assert_eq!(summary(&engine, key).system_prompt_sent, None);

    // Not through ACP: before the first prompt's words (the fake agent answers those).
    for _ in 0..2 {
        assert_eq!(
            said(&engine, key, "setup"),
            "system prompt: none; directories: []; resumes: 0"
        );
    }
    let expected = crate::agents::instructions::system_prompt(false, Some("Be brief."), None).unwrap();
    let instructed = format!("Instructions for this session:\n\n{expected}\n\n---\n\nsetup");
    assert_eq!(prompts(&engine, key), [instructed.as_str(), "setup", "prompts"]);
    assert_eq!(summary(&engine, key).system_prompt_sent, Some(SystemPromptSent::Prompt));
    // The transcript has the user's words only.
    let first = transcript(&engine, key).entries.into_iter().next().unwrap().entry;
    assert!(matches!(first, Entry::Message { role: MessageRole::User, text, .. } if text == "setup"));

    block_on(engine.close_session(key)).unwrap();
    block_on(engine.resume_session(key)).unwrap();
    assert_eq!(
        said(&engine, key, "setup"),
        "system prompt: none; directories: []; resumes: 1"
    );
    assert_eq!(
        prompts(&engine, key),
        [instructed.as_str(), "setup", "prompts", "setup", "prompts"]
    );
    block_on(engine.close_session(key)).unwrap();
}

#[test]
fn after_a_restart_sessions_are_detached_and_resume_with_their_system_prompt_and_directories() {
    let dir = TempDir::new();
    let flags = ["--resume", "--system-prompt", "--additional-directories"];
    let engine1 = engine_in(&dir, &flags);
    let directories = vec![dir.0.join("docs"), dir.0.join("specs")];
    let key = start(
        &engine1,
        &dir,
        StartOptions {
            additional_directories: directories.clone(),
            system_prompt: Some("Be brief.".into()),
            about: None,
            links: Vec::new(),
        },
    );
    block_on(engine1.prompt_text(key, "hello".into())).unwrap();
    let before = transcript(&engine1, key).entries.len();
    drop(engine1);
    // The agent ended with the engine.
    assert_eq!(all_ended(&dir), 1);

    let engine2 = engine_in(&dir, &flags);
    let session = summary(&engine2, key);
    assert_eq!(session.status, SessionStatus::Detached);
    assert_eq!(session.additional_directories, directories);
    assert!(matches!(
        block_on(engine2.prompt_text(key, "hello".into())),
        Err(Error::NotRunning(_))
    ));
    // Nothing was started meanwhile.
    assert_eq!(all_ended(&dir), 1);

    block_on(engine2.resume_session(key)).unwrap();
    assert_eq!(summary(&engine2, key).status, SessionStatus::Open);
    let directories = serde_json::to_string(&directories).unwrap();
    let expected = crate::agents::instructions::system_prompt(true, Some("Be brief."), None).unwrap();
    assert_eq!(
        said(&engine2, key, "setup"),
        format!("system prompt: {expected}; directories: {directories}; resumes: 1")
    );
    // The transcript goes on from where it was.
    assert_eq!(transcript(&engine2, key).entries.len(), before + 2);
    drop(engine2);
    assert_eq!(all_ended(&dir), 2);
}

#[test]
fn a_session_its_agent_cannot_resume_stays_as_history() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let key = start(&engine, &dir, StartOptions::default());
    block_on(engine.prompt_text(key, "hello".into())).unwrap();
    block_on(engine.close_session(key)).unwrap();

    let resumed = block_on(engine.resume_session(key));

    assert!(
        matches!(&resumed, Err(Error::NotResumable { session, why: AgentFailure::Unsupported { what } }) if *session == key && what == "resuming sessions"),
        "{resumed:?}"
    );
    let session = summary(&engine, key);
    assert_eq!(session.status, SessionStatus::Detached);
    assert_eq!(transcript(&engine, key).entries.len(), 4, "the transcript is kept");
    assert_eq!(all_ended(&dir), 2, "the agent started to resume it was stopped");
}

#[test]
fn a_session_the_agent_no_longer_knows_stays_as_history() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--resume"]);
    let key = start(&engine, &dir, StartOptions::default());
    block_on(engine.close_session(key)).unwrap();
    std::fs::remove_file(state(&dir)).unwrap();

    let resumed = block_on(engine.resume_session(key));

    assert!(
        matches!(
            &resumed,
            Err(Error::NotResumable {
                why: AgentFailure::UnknownSession { .. },
                ..
            })
        ),
        "{resumed:?}"
    );
    assert_eq!(summary(&engine, key).status, SessionStatus::Detached);
    assert_eq!(all_ended(&dir), 2);
}

#[test]
fn an_agent_ending_by_itself_detaches_its_session() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let key = start(&engine, &dir, StartOptions::default());

    let crashed = block_on(engine.prompt_text(key, "crash".into()));

    assert!(
        matches!(crashed, Err(Error::Agent(AgentFailure::Crashed { .. }))),
        "{crashed:?}"
    );
    super::eventually(|| summary(&engine, key).status == SessionStatus::Detached);
    assert!(matches!(
        block_on(engine.prompt_text(key, "hello".into())),
        Err(Error::NotRunning(_))
    ));
}

#[test]
fn closing_a_session_stops_its_agent_with_or_without_session_close() {
    for flags in [&["--close"][..], &[]] {
        let dir = TempDir::new();
        let engine = engine_in(&dir, flags);
        let key = start(&engine, &dir, StartOptions::default());

        block_on(engine.close_session(key)).unwrap();

        assert_eq!(summary(&engine, key).status, SessionStatus::Closed, "{flags:?}");
        assert_eq!(all_ended(&dir), 1, "{flags:?}");
        assert_eq!(engine.shared.sessions.count(), 0);
        // Closed already: nothing more to do.
        block_on(engine.close_session(key)).unwrap();
    }
}

#[test]
fn deleting_a_running_session_stops_its_agent_and_deletes_it_there_when_it_can() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--delete", "--list", "--close"]);
    let kept = start(&engine, &dir, StartOptions::default());
    let key = start(&engine, &dir, StartOptions::default());
    block_on(engine.prompt_text(key, "hello".into())).unwrap();

    assert_eq!(block_on(engine.delete_session(key)).unwrap(), AgentDeletion::Deleted);

    assert!(block_on(engine.session(key)).unwrap().is_none());
    assert_eq!(
        block_on(engine.sessions())
            .unwrap()
            .iter()
            .map(|session| session.key)
            .collect::<Vec<_>>(),
        [kept]
    );
    let listed = block_on(engine.list_agent_sessions("fake".into(), None)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].stored, Some(kept));
    assert!(matches!(
        block_on(engine.delete_session(key)),
        Err(Error::UnknownSession(_))
    ));
    block_on(engine.close_session(kept)).unwrap();
    // Both sessions' agents, and the one listing.
    assert_eq!(all_ended(&dir), 3);
}

#[test]
fn a_session_is_deleted_here_whatever_its_agent_does() {
    let dir = TempDir::new();
    // Detached, the agent started to delete it.
    let engine = engine_in(&dir, &["--delete"]);
    let key = start(&engine, &dir, StartOptions::default());
    block_on(engine.close_session(key)).unwrap();
    assert_eq!(block_on(engine.delete_session(key)).unwrap(), AgentDeletion::Deleted);
    assert_eq!(all_ended(&dir), 2);
    drop(engine);

    // An agent that does not delete sessions.
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let key = start(&engine, &dir, StartOptions::default());
    assert_eq!(
        block_on(engine.delete_session(key)).unwrap(),
        AgentDeletion::Unsupported
    );
    assert_eq!(block_on(engine.sessions()).unwrap().len(), 0);
    assert_eq!(all_ended(&dir), 1);

    // An agent that cannot start.
    let listed = gargouille_model::agent::AgentSession {
        id: gargouille_model::agent::SessionId("elsewhere".into()),
        folder: dir.0.clone(),
        additional_directories: Vec::new(),
        title: None,
        updated_at: None,
        stored: None,
    };
    let key = block_on(engine.import_agent_session("missing".into(), listed)).unwrap();
    let deletion = block_on(engine.delete_session(key)).unwrap();
    assert!(
        matches!(&deletion, AgentDeletion::Failed(AgentFailure::NotInstalled { .. })),
        "{deletion:?}"
    );
    assert_eq!(block_on(engine.sessions()).unwrap().len(), 0);
}

#[test]
fn a_session_whose_folder_is_gone_says_so_and_not_that_its_agent_is_missing() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--resume"]);
    let folder = dir.0.join("gone");
    std::fs::create_dir(&folder).unwrap();
    let key = block_on(engine.start_session("fake".into(), folder.clone(), StartOptions::default())).unwrap();
    block_on(engine.close_session(key)).unwrap();
    std::fs::remove_dir(&folder).unwrap();

    let refused = block_on(engine.resume_session(key));

    assert!(
        matches!(&refused, Err(Error::Agent(AgentFailure::Other { message, .. })) if message.contains("gone")),
        "{refused:?}"
    );
}

#[test]
fn a_session_started_elsewhere_is_listed_imported_and_resumed() {
    let elsewhere = TempDir::new();
    let other = engine_in(&elsewhere, &["--list", "--resume"]);
    let mut started = Vec::new();
    for prompt in ["one", "two", "three"] {
        let key = start(&other, &elsewhere, StartOptions::default());
        block_on(other.prompt_text(key, prompt.into())).unwrap();
        block_on(other.close_session(key)).unwrap();
        started.push(summary(&other, key).agent_session);
    }
    drop(other);

    // Another Gargouille, the same agent (its sessions in the same state file).
    let dir = TempDir::new();
    let (state, pids) = (state(&elsewhere), pid_file(&dir));
    let engine = start_with_fake_agent(&dir, &["--state", &state, "--pid-file", &pids, "--list", "--resume"]);

    // Three sessions, two per page: every page read.
    let listed = block_on(engine.list_agent_sessions("fake".into(), Some(elsewhere.0.clone()))).unwrap();
    let mut ids: Vec<_> = listed.iter().map(|session| session.id.clone()).collect();
    ids.sort();
    started.sort();
    assert_eq!(ids, started);
    assert!(listed.iter().all(|session| session.stored.is_none()));
    assert_eq!(
        block_on(engine.list_agent_sessions("fake".into(), Some(dir.0.clone())))
            .unwrap()
            .len(),
        0
    );

    let one = listed
        .iter()
        .find(|session| session.title.as_deref() == Some("one"))
        .unwrap();
    let key = block_on(engine.import_agent_session("fake".into(), one.clone())).unwrap();
    // Once only.
    assert_eq!(
        block_on(engine.import_agent_session("fake".into(), one.clone())).unwrap(),
        key
    );
    let session = summary(&engine, key);
    assert_eq!(session.status, SessionStatus::Detached);
    assert_eq!(session.shown_title(), Some("one"));
    assert_eq!(session.folder, Path::new(&elsewhere.0));
    assert_eq!(transcript(&engine, key).entries.len(), 0);
    let listed = block_on(engine.list_agent_sessions("fake".into(), None)).unwrap();
    assert_eq!(listed.iter().filter(|session| session.stored == Some(key)).count(), 1);

    block_on(engine.resume_session(key)).unwrap();
    assert_eq!(prompts(&engine, key), ["one", "prompts"]);
    block_on(engine.close_session(key)).unwrap();
    assert_eq!(all_ended(&dir), 4, "three listings and a resume");
}

#[test]
fn directories_the_agent_does_not_take_fail_the_start_and_store_nothing() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);

    let started = block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        StartOptions {
            additional_directories: vec![PathBuf::from("/elsewhere")],
            ..StartOptions::default()
        },
    ));

    assert!(
        matches!(&started, Err(Error::Agent(AgentFailure::Unsupported { what })) if what == "additional directories"),
        "{started:?}"
    );
    assert_eq!(block_on(engine.sessions()).unwrap().len(), 0);
    assert_eq!(all_ended(&dir), 1);
}

/// A session stored without an agent, for what the tests queue themselves.
fn stored_session(engine: &Engine, dir: &TempDir, agent_session: &str) -> SessionKey {
    use gargouille_model::agent::SessionId;
    use gargouille_store::NewSession;

    let agent_session = SessionId(agent_session.into());
    let now = gargouille_model::Timestamp::now();
    engine
        .shared
        .store
        .write(|w| {
            w.create_session(&NewSession {
                agent: "fake",
                agent_session: &agent_session,
                folder: &dir.0,
                additional_directories: &[],
                about: None,
                agent_title: None,
                system_prompt: None,
                system_prompt_sent: None,
                status: SessionStatus::Open,
                created_at: now,
                updated_at: now,
                starting: false,
            })
        })
        .unwrap()
        .0
}

fn agent_chunk(id: &str, text: &str) -> std::sync::Arc<gargouille_model::agent::Update> {
    std::sync::Arc::new(gargouille_model::agent::Update::Message(
        gargouille_model::agent::MessageChunk {
            role: MessageRole::Agent,
            id: Some(id.into()),
            text: text.into(),
            replaces: false,
        },
    ))
}

/// What agents told just before the app quits is written all the same: dropping the engine
/// writes everything queued first, however loaded the machine (no time limit to miss).
#[test]
fn what_is_queued_when_the_engine_is_dropped_is_written() {
    use gargouille_store::Store;

    const CHUNKS: usize = 5000;
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let key = stored_session(&engine, &dir, "burst");

    // A burst of messages, each its own entry, then the app quits at once.
    for number in 0..CHUNKS {
        engine
            .shared
            .transcripts
            .update(key, agent_chunk(&format!("m-{number}"), &number.to_string()));
    }
    drop(engine);

    let store = Store::open(&dir.0.join("gargouille.db")).unwrap();
    let transcript = store.read(|r| r.transcript(key)).unwrap().unwrap();
    assert_eq!(transcript.entries.len(), CHUNKS);
    assert!(
        matches!(&transcript.entries[CHUNKS - 1].entry, Entry::Message { text, .. } if *text == (CHUNKS - 1).to_string())
    );
}

/// Once the engine is dropping, nothing more is taken: what an agent tells while it is stopped
/// is not written after the store was let go.
#[test]
fn a_dropped_queue_takes_nothing_more() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let transcripts = engine.shared.transcripts.clone();
    drop(engine);
    // Neither blocks nor panics.
    transcripts.update(SessionKey(1), agent_chunk("m", "late"));
    assert_eq!(transcripts.pending(), 0);
}

/// The folders under `root`, by name.
fn folders_in(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        },
    );
    names.sort();
    names
}

/// A session given a new folder (several items chosen together, #603) works in a new empty
/// folder made under the root given, its root made first; two starts never share one. Deleted,
/// the session takes its folder with it only while it is empty: what the agent wrote stays.
#[test]
fn a_session_in_a_new_folder_gets_one_of_its_own_removed_with_it_only_while_empty() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &["--delete"]);
    let root = dir.0.join("sessions").join("new");
    let new_folder = || Workplace::NewFolderIn(root.clone());
    let first = block_on(engine.start_session("fake".into(), new_folder(), StartOptions::default())).unwrap();
    let second = block_on(engine.start_session("fake".into(), new_folder(), StartOptions::default())).unwrap();
    let (one, two) = (summary(&engine, first).folder, summary(&engine, second).folder);
    assert_ne!(one, two, "each its own");
    for folder in [&one, &two] {
        assert_eq!(folder.parent(), Some(root.as_path()), "under the root");
        assert!(folder.is_dir());
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0, "empty");
    }
    assert_eq!(folders_in(&root).len(), 2);

    // The agent wrote in the second one: it stays, the first goes.
    std::fs::write(two.join("notes.md"), "kept").unwrap();
    block_on(engine.delete_session(first)).unwrap();
    block_on(engine.delete_session(second)).unwrap();
    assert!(!one.exists(), "empty: removed with its session");
    assert!(two.join("notes.md").is_file(), "not empty: kept");

    // A session in a folder of the user's never takes it, empty or not.
    let mine = dir.0.join("mine");
    std::fs::create_dir(&mine).unwrap();
    let key = block_on(engine.start_session("fake".into(), mine.clone(), StartOptions::default())).unwrap();
    block_on(engine.delete_session(key)).unwrap();
    assert!(mine.is_dir(), "the user's folder stays");
}

/// A start that fails leaves no folder behind.
#[test]
fn a_session_that_does_not_start_leaves_no_new_folder() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let root = dir.0.join("sessions");
    let in_root = || Workplace::NewFolderIn(root.clone());
    // An agent not configured: refused before anything is made, the root included.
    assert!(block_on(engine.start_session("missing".into(), in_root(), StartOptions::default())).is_err());
    assert!(!root.exists(), "nothing made");
    // The agent starts but fails: the folder made for it goes, the root stays.
    let engine = engine_in(&dir, &["--fail-initialize"]);
    let refused = block_on(engine.start_session("fake".into(), in_root(), StartOptions::default()));
    assert!(refused.is_err());
    assert!(root.is_dir(), "the root was made");
    assert_eq!(folders_in(&root), Vec::<String>::new(), "its folder removed");
}

fn draft_in(root: &Path, agent: &str) -> SessionDraft {
    SessionDraft {
        agent: agent.into(),
        workplace: Workplace::NewFolderIn(root.to_path_buf()),
        options: StartOptions::default(),
        before: StartSteps::default(),
    }
}

/// A draft costs nothing: its first message starts it, in a new folder of its own, the message
/// sent with the items it names, the turn going on after the start answered.
#[test]
fn a_draft_session_is_started_by_its_first_message() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let root = dir.0.join("sessions");
    let draft = draft_in(&root, "fake");
    assert!(!root.exists(), "a draft makes nothing");
    assert_eq!(block_on(engine.sessions()).unwrap(), Vec::new());

    let item = gargouille_model::ItemKey::change("github", "github.com", "acme/widget", 7);
    let starting = engine.start_with_message(
        draft,
        FirstMessage {
            text: "hello there".into(),
            attachments: Vec::new(),
            items: vec![item],
            review: None,
        },
    );
    let progress = starting.steps();
    let (key, turn) = block_on(starting).unwrap().keep();
    // Its folder is no step of its own.
    let steps = progress.now();
    let actions: Vec<_> = steps.iter().map(|step| step.action.clone()).collect();
    assert_eq!(
        actions,
        [
            StartAction::Read {
                items: vec!["acme/widget#7".into()]
            },
            StartAction::Agent
        ]
    );
    assert_eq!(block_on(turn).unwrap(), StopReason::EndTurn);
    let transcript = transcript(&engine, key);
    assert_eq!(
        transcript.summary.folder.parent(),
        Some(root.as_path()),
        "in a new folder"
    );
    let said = transcript
        .entries
        .iter()
        .find_map(|entry| match &entry.entry {
            Entry::Message {
                role: MessageRole::User,
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(said, "hello there", "the transcript keeps the user's words");
    assert!(
        transcript
            .system_prompt
            .as_deref()
            .is_some_and(|prompt| prompt.contains("acme/widget#7")),
        "the items in the session's system prompt: {:?}",
        transcript.system_prompt
    );
}

/// A session its first message starts is not listed until its starter keeps it: nothing acts
/// on it before (a list, "the latest about an item"). Never kept (the app quit while it
/// started), it goes with its folder when the engine starts again.
#[test]
fn a_session_starting_is_listed_once_kept_and_one_never_kept_goes_at_the_next_start() {
    let dir = TempDir::new();
    let root = dir.0.join("sessions");
    {
        let engine = engine_in(&dir, &[]);
        let started = block_on(engine.start_with_message(
            draft_in(&root, "fake"),
            FirstMessage {
                text: "hello".into(),
                ..FirstMessage::default()
            },
        ))
        .unwrap();
        assert_eq!(
            block_on(engine.sessions()).unwrap(),
            Vec::new(),
            "not listed before it is kept"
        );
        let (key, turn) = started.keep();
        block_on(turn).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while block_on(engine.sessions())
            .unwrap()
            .iter()
            .all(|summary| summary.key != key)
        {
            assert!(std::time::Instant::now() < deadline, "listed once kept");
            std::thread::sleep(Duration::from_millis(10));
        }

        // One never kept nor dropped: the app quit meanwhile.
        let left = block_on(engine.start_with_message(
            draft_in(&root, "fake"),
            FirstMessage {
                text: "left".into(),
                ..FirstMessage::default()
            },
        ))
        .unwrap();
        std::mem::forget(left);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    }
    let engine = engine_in(&dir, &[]);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_dir(&root).unwrap().count() > 1 {
        assert!(std::time::Instant::now() < deadline, "its folder goes");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(block_on(engine.sessions()).unwrap().len(), 1, "the kept one only");
}

/// A first message that cannot go leaves nothing behind (no folder, no session, no agent
/// running) and is given back whole; so does an agent that cannot start.
#[test]
fn a_first_message_that_cannot_go_leaves_nothing_and_is_given_back() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let root = dir.0.join("sessions");
    let message = FirstMessage {
        text: "keep me".into(),
        attachments: vec![Attachment::File {
            path: dir.0.join("no-such-file.txt"),
        }],
        items: Vec::new(),
        review: None,
    };
    let Err(Error::Unsent(unsent)) = block_on(engine.start_with_message(draft_in(&root, "fake"), message.clone()))
    else {
        panic!("the first message went");
    };
    assert_eq!(unsent.message, message);
    assert!(matches!(unsent.error, Error::Attachment(_)), "{}", unsent.error);
    assert_eq!(block_on(engine.sessions()).unwrap(), Vec::new(), "nothing stored");
    assert_eq!(folders_in(&root), Vec::<String>::new(), "no folder left");
    assert_eq!(
        all_ended(&dir),
        0,
        "a file that is not there is refused before any agent starts"
    );
    assert!(!root.exists(), "nor any folder made");

    // Nor is any of its steps to blame: the file is.
    let starting = engine.start_with_message(draft_in(&root, "fake"), message.clone());
    let progress = starting.steps();
    assert!(block_on(starting).is_err());
    assert_eq!(progress.now().failed(), None);

    let Err(Error::Unsent(unsent)) = block_on(engine.start_with_message(draft_in(&root, "missing"), message.clone()))
    else {
        panic!("the session started");
    };
    assert_eq!(unsent.message, message);
    assert_eq!(block_on(engine.sessions()).unwrap(), Vec::new());
}

/// Waits (5 s at most) until no session is stored and no folder is left under `root`, every
/// agent started in `dir` having ended; how many agents were started.
fn nothing_left(engine: &Engine, dir: &TempDir, root: &Path) -> usize {
    let started = all_ended(dir);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !(block_on(engine.sessions()).unwrap().is_empty() && folders_in(root).is_empty()) {
        assert!(std::time::Instant::now() < deadline, "a session or its folder stays");
        std::thread::sleep(Duration::from_millis(20));
    }
    started
}

/// A start whose answer nobody waits for any more (its draft closed while it starts) stops at
/// its next step and leaves nothing: its agent stopped, its folder removed, no session stored.
#[cfg(unix)]
#[test]
fn a_start_nobody_waits_for_leaves_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    // An agent that says it runs (its pid), then takes a while to start.
    let script = dir.0.join("slow-agent");
    let sleep = gargouille_platform::find_program("sleep").expect("sleep");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ >> '{}'\n'{}' 0.5\nexec '{}' \"$@\"\n",
            pid_file(&dir),
            sleep.display(),
            super::fake_agent().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.0.join("agents.toml");
    let mut file = crate::AgentsFile::open(&path).unwrap();
    file.set_agent(&crate::NewAgent {
        id: "slow".into(),
        name: "Slow".into(),
        command: script.display().to_string(),
        args: vec!["--state".into(), state(&dir)],
        env: Vec::new(),
    })
    .unwrap();
    file.save().unwrap();
    block_on(engine.set_agents(crate::AgentsConfig::load(&path).unwrap())).unwrap();
    let root = dir.0.join("sessions");
    let message = FirstMessage {
        text: "hello".into(),
        ..FirstMessage::default()
    };

    let start = engine.start_with_message(draft_in(&root, "slow"), message);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(pid_file(&dir)).unwrap_or_default().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the agent never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Given up while its agent starts.
    drop(start);
    assert_eq!(nothing_left(&engine, &dir, &root), 1);
}

/// A session started by its first message is the caller's only once kept: dropped unkept (its
/// answer arrived after its draft closed), it goes with its agent and folder.
#[test]
fn a_started_session_not_kept_is_removed() {
    let dir = TempDir::new();
    let engine = engine_in(&dir, &[]);
    let root = dir.0.join("sessions");
    let message = FirstMessage {
        text: "hello".into(),
        ..FirstMessage::default()
    };
    let started = block_on(engine.start_with_message(draft_in(&root, "fake"), message)).unwrap();
    // Started (its folder made), not listed until kept.
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "started");
    assert_eq!(
        block_on(engine.sessions()).unwrap().len(),
        0,
        "not listed before it is kept"
    );
    drop(started);
    assert_eq!(nothing_left(&engine, &dir, &root), 1);
}
