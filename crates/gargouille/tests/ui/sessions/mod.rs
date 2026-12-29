//! Sessions with agents, on the fake agent: the conversation, its state, the list.

mod attachments;
mod background;
mod git;
mod options;
mod start;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gargouille::Workspace;
use gargouille::state::SessionModel;
use gargouille_model::agent::SessionKey;
use gargouille_model::{FeedEntry, Reason};
use gargouille_platform::{ProgramPath, Programs};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window, point};

use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, child, child_of, click, click_labelled, engine, entry, fake_agent, focused,
    in_margin, key, label_of, open_workspace, painted, permission_request, place, question_request, row_id, send,
    session_model, session_starts, setup, setup_with_git, start_again, start_in_folder, state_label, tab_says,
    tab_status, tab_to, tabs, tabs_now, wait_until, write_agents, write_first_message,
};

#[gpui_kit::test]
fn a_session_started_in_the_agents_place_streams_the_agents_reply(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    let key = start_in_folder(cx, window, &workspace, &dir.0);
    wait_until(cx, window, |window, _| {
        window.try_find(format!("session-row-{}", key.0)).is_some()
    });
    cx.update_window(window, |_, window, _| {
        let row = window.find(format!("session-row-{}", key.0));
        assert_eq!(row.role(), Some(Role::ListBoxOption));
        assert_eq!(row.selected(), Some(true), "the list follows the tab");
        assert_eq!(window.find("session-composer").role(), Some(Role::Form));
    })
    .unwrap();

    send(cx, window, &workspace, key, "hello");
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    // The agent's tool call, folded.
    wait_until(cx, window, |window, _| {
        painted(window).lines().any(|line| line == "1 step")
    });
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(text.contains("hello"), "the user's message: {text}");
    })
    .unwrap();
}

/// The agent's checklist is on its card above the composer, not in the chat: folded until the user
/// opens it, gone with their next message once it is done (#931).
#[gpui_kit::test]
fn the_agents_checklist_is_above_the_composer_until_done(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let step = |window: &Window, label: &str| {
        window
            .find_all_by_label(label)
            .into_iter()
            .any(|element| element.role() == Some(Role::ListItem))
    };

    send(cx, window, &workspace, key, "steps");
    wait_until(cx, window, |window, _| window.try_find("session-plan").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find_by_label("1 of 3 steps done").is_some(), "its bar");
        assert!(painted(window).contains("Write the test"), "the step it is on");
        assert!(!painted(window).contains("Fix it"), "folded, and not in the chat");
        let card = window.find("session-plan").bounds();
        assert!(card.bottom() <= window.find("session-composer").bounds().top());
    })
    .unwrap();
    click_labelled(cx, window, "Plan");
    wait_until(cx, window, |window, _| step(window, "Fix it"));

    // The same plan, its one step done.
    send(cx, window, &workspace, key, "hello");
    wait_until(cx, window, |window, _| painted(window).contains("1 step done"));
    send(cx, window, &workspace, key, "/echo thanks");
    wait_until(cx, window, |window, _| window.try_find("session-plan").is_none());
}

/// The seq of the first entry of `model` that `is` holds.
fn entry_seq(
    cx: &mut TestAppContext,
    model: &gpui_kit::Entity<SessionModel>,
    is: impl Fn(&gargouille_model::agent::Entry) -> bool,
) -> Option<i64> {
    cx.update(|cx| {
        model
            .read(cx)
            .entries()
            .iter()
            .find(|entry| is(&entry.entry))
            .map(|entry| entry.seq)
    })
}

#[gpui_kit::test]
fn a_permission_answered_in_the_conversation_reaches_the_agent(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "permission");
    wait_until(cx, window, |_, cx| {
        model
            .read(cx)
            .entries()
            .iter()
            .any(|entry| matches!(entry.entry, gargouille_model::agent::Entry::Permission { .. }))
    });
    let seq = entry_seq(cx, &model, |entry| {
        matches!(entry, gargouille_model::agent::Entry::Permission { .. })
    })
    .unwrap();
    let confirmation = format!("session-permission-{seq}");
    wait_until(cx, window, |window, _| {
        window.try_find(format!("{confirmation}-option-0")).is_some()
    });
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() == Some("Needs you")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(confirmation.clone()).role(), Some(Role::Group));
        assert_eq!(window.find(format!("{confirmation}-option-0")).label(), Some("Allow"));
        assert!(
            painted(window).contains("waits for your answer"),
            "the composer says it waits"
        );
        let row = window.find(format!("session-row-{}", key.0));
        assert_eq!(
            row.label(),
            Some(format!("Session {}, Needs you", key.0).as_str()),
            "the row too"
        );
        assert_eq!(window.find("session-state").role(), Some(Role::Status));
    })
    .unwrap();

    cx.update_window(window, |_, window, cx| {
        window.click(format!("{confirmation}-option-0"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| painted(window).contains("selected allow"));
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find(format!("{confirmation}-option-0")).is_none(),
            "answered: no options"
        );
        assert!(painted(window).contains("Answered: Allow"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_question_is_checked_by_field_then_its_answer_reaches_the_agent(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "question");
    let is_question =
        |entry: &gargouille_model::agent::Entry| matches!(entry, gargouille_model::agent::Entry::Question { .. });
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| is_question(&entry.entry))
    });
    let seq = entry_seq(cx, &model, is_question).unwrap();
    let form = format!("session-question-{seq}");
    let name_field = cx.update(|cx| {
        model.read(cx).entries().iter().find_map(|entry| match &entry.entry {
            gargouille_model::agent::Entry::Question { question, .. } => {
                question.fields.iter().position(|field| field.key == "name")
            }
            _ => None,
        })
    });
    let name_field = format!("{form}-field-{}", name_field.unwrap());
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&form, "submit")).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(form.clone()).role(), Some(Role::Form));
    })
    .unwrap();

    // Sent without the required name: refused by field, nothing reaches the agent.
    cx.update_window(window, |_, window, cx| window.click(child_of(&form, "submit"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&name_field, "error")).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert!(!painted(window).contains("accepted"), "the agent still waits");
    })
    .unwrap();

    // The form is tall: the reader scrolls up to its first field.
    let input = child_of(&name_field, "input");
    for _ in 0..50 {
        let visible = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(input.clone()).is_some_and(|input| input.visible())
            })
            .unwrap();
        if visible {
            break;
        }
        cx.update_window(window, |_, window, cx| {
            window.scroll(
                "session-conversation",
                gpui_kit::ScrollDelta::Pixels(point(Pixels::from(0.0), Pixels::from(100.0))),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(window, |_, window, cx| {
        window.click(input.clone(), cx);
        window.input("Ada", cx);
    })
    .unwrap();
    tab_to(cx, window, &child_of(&form, "submit"));
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| painted(window).contains("accepted"));
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(text.contains("Ada"), "the answer the agent got: {text}");
        assert!(text.contains("Answer sent"), "{text}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_running_turn_is_cancelled_from_the_composer(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);

    send(cx, window, &workspace, key, "wait");
    wait_until(cx, window, |window, _| {
        window.try_find(child("session-composer", "stop")).is_some()
    });
    assert_eq!(state_label(cx, window), "Running");
    cx.update_window(window, |_, window, cx| {
        window.click(child("session-composer", "stop"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() == Some("Cancelled")
    });
    wait_until(cx, window, |window, _| painted(window).contains("late"));
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find(child("session-composer", "stop")).is_none(),
            "send again"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_session_tab_says_its_agent_works_or_waits_for_you_until_the_turn_ends(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    assert_eq!(tab_status(cx, window, 0), (None, false), "nothing runs: no status");

    // A turn running: working, until it is stopped.
    send(cx, window, &workspace, key, "wait");
    tab_says(cx, window, 0, Some("Working"));
    let panel = session_panel(cx, &workspace, key);
    cx.update(|cx| panel.update(cx, |panel, cx| panel.cancel(cx)));
    tab_says(cx, window, 0, None);

    // A permission asked: the agent waits for the user, until the turn ends.
    send(cx, window, &workspace, key, "permission-wait");
    let model = session_model(cx, &workspace, key);
    permission_request(cx, window, &model);
    tab_says(cx, window, 0, Some("Waiting for you"));
    cx.update(|cx| panel.update(cx, |panel, cx| panel.cancel(cx)));
    tab_says(cx, window, 0, None);
}

#[gpui_kit::test]
fn a_tab_not_shown_follows_its_agent_too(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    // A second session's tab, active: the first one's is behind it.
    start_in_folder(cx, window, &workspace, &dir.0);
    assert_eq!(
        tabs(cx, window).iter().map(|(_, active)| *active).collect::<Vec<_>>(),
        [false, true]
    );

    let engine = engine(cx, &workspace);
    let _turn = engine.prompt_text(key, "permission-wait".into());
    tab_says(cx, window, 0, Some("Waiting for you"));
    assert_eq!(tab_status(cx, window, 1), (None, false), "the active one does nothing");
    let panel = session_panel(cx, &workspace, key);
    cx.update(|cx| panel.update(cx, |panel, cx| panel.cancel(cx)));
    tab_says(cx, window, 0, None);
}

#[gpui_kit::test]
fn a_session_tab_counts_the_work_running_in_the_background(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);

    // A turn running with a watcher and a terminal in the background.
    send(cx, window, &workspace, key, "background-wait");
    tab_says(cx, window, 0, Some("Working · 2 in the background"));
}

#[gpui_kit::test]
fn a_session_whose_turn_ended_with_work_in_the_background_is_not_idle(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);

    // Its turn ends, a watcher still running in the background.
    send(cx, window, &workspace, key, "background-tool");
    tab_says(cx, window, 0, Some("1 in the background"));
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() == Some("In the background")
    });
    // Its row in the Agents list says so too, not "Idle".
    click(cx, window, "place-agents");
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| {
        window
            .try_find(row.clone())
            .and_then(|row| row.label().map(str::to_owned))
            .is_some_and(|label| label.ends_with(", In the background"))
    });
}

#[gpui_kit::test]
fn an_item_tab_says_its_conversations_agent_works(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    assert_eq!(tab_status(cx, window, 0), (None, false), "no conversation: no status");

    write_first_message(cx, window, "wait");
    session_starts(cx, window);
    tab_says(cx, window, 0, Some("Working"));
    assert_eq!(
        tabs(cx, window),
        [("Work on acme/widget#1".to_owned(), true)],
        "the item's tab, named after its session"
    );
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    let panel = session_panel(cx, &workspace, key);
    cx.update(|cx| panel.update(cx, |panel, cx| panel.cancel(cx)));
    tab_says(cx, window, 0, None);
}

#[gpui_kit::test]
fn an_item_tab_is_named_after_its_session_which_it_follows(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    // No session yet: the item's reference.
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)]);

    write_first_message(cx, window, "wait");
    session_starts(cx, window);
    tab_says(cx, window, 0, Some("Working"));
    // Started: the session's name, as the sessions list says it.
    assert_eq!(tabs(cx, window), [("Work on acme/widget#1".to_owned(), true)]);
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    // Renamed, the tab follows, as the sessions list does.
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.rename_session(key, Some("Cache the reader".into()))).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find("tabs-tab-0")
            .and_then(|tab| tab.label().map(str::to_owned))
            .as_deref()
            == Some("Cache the reader")
    });
    let close = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find("tabs-close-0").label().map(str::to_owned)
        })
        .unwrap();
    assert_eq!(close.as_deref(), Some("Close Cache the reader"));

    let panel = session_panel(cx, &workspace, key);
    cx.update(|cx| panel.update(cx, |panel, cx| panel.cancel(cx)));
    tab_says(cx, window, 0, None);
}

#[gpui_kit::test]
fn a_session_detached_by_a_restart_is_resumed_or_explained(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let state = dir.0.join("agent-state.json");
    write_agents(&dir, &["--state", state.to_str().unwrap(), "--resume"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    send(cx, window, &workspace, key, "hello");
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    // A session of an agent that cannot resume, started through the engine.
    let plain = futures::executor::block_on(engine(cx, &workspace).start_session(
        "plain".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();

    // Gargouille started again: its sessions are detached.
    let (window, workspace) = start_again(cx, window, workspace, setup(&dir, &fake, SOURCES));
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| window.try_find("place-agents").is_some());
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    cx.update_window(window, |_, window, cx| window.click(row.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-resume").is_some());
    // Its history stays.
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    assert_eq!(state_label(cx, window), "Detached");
    cx.update_window(window, |_, window, cx| window.click("session-resume", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-resume").is_none());
    send(cx, window, &workspace, key, "prompts");
    wait_until(cx, window, |window, _| painted(window).contains("hello"));
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() == Some("Idle")
    });

    // The other one cannot be resumed: it stays as history, and says why.
    let other = format!("session-row-{}", plain.0);
    cx.update_window(window, |_, window, cx| window.click(other.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-resume").is_some());
    cx.update_window(window, |_, window, cx| window.click("session-resume", cx))
        .unwrap();
    wait_until(cx, window, |window, _| painted(window).contains("can't resume it"));
}

#[gpui_kit::test]
fn the_session_list_follows_the_engine(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("agents-empty").is_some());

    let engine = engine(cx, &workspace);
    let key = futures::executor::block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    futures::executor::block_on(engine.rename_session(key, Some("Cache the reader".into()))).unwrap();
    wait_until(cx, window, |window, _| {
        window
            .find(row.clone())
            .label()
            .is_some_and(|label| label.starts_with("Cache the reader"))
    });
    futures::executor::block_on(engine.prompt_text(key, "hello".into())).unwrap();
    wait_until(cx, window, |window, _| {
        window.find(row.clone()).label() == Some("Cache the reader, Idle, new")
    });

    // Opened: read.
    cx.update_window(window, |_, window, cx| window.click(row.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find(row.clone()).label() == Some("Cache the reader, Idle")
    });
    assert_eq!(tabs(cx, window), [("Cache the reader".to_owned(), true)]);

    // Marked done: in the done group; deleted once confirmed: gone, with its tab.
    cx.update_window(window, |_, window, cx| window.click("session-done", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find("session-done").label() == Some("Mark not done")
    });
    cx.update_window(window, |_, window, cx| window.click("session-delete", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    cx.update_window(window, |_, window, cx| window.click("ok", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("agents-empty").is_some());
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
}

/// The only open tab's session deleted while the focus is in its tab: its tab closes and the
/// empty centre's action takes the focus (#625). Every close moves it, not only the tab bar's.
#[gpui_kit::test]
fn deleting_the_last_tabs_session_gives_the_focus_to_the_empty_centre(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    wait_until(cx, window, |window, _| window.try_find("session-delete").is_some());
    assert_eq!(tabs(cx, window).len(), 1);

    tab_to(cx, window, &"session-delete".into());
    futures::executor::block_on(engine(cx, &workspace).delete_session(key)).unwrap();
    wait_until(cx, window, |window, _| window.try_find("center-none").is_some());
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    assert!(
        focused(cx, window, &"center-none-start".into()),
        "the empty centre's action has the focus the tab had"
    );
}

#[gpui_kit::test]
fn a_sessions_state_agent_folder_and_actions_are_in_the_head(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    start_in_folder(cx, window, &workspace, &dir.0);

    wait_until(cx, window, |window, _| window.try_find("head-part-1").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let said = |id: &str| {
            let part = window.find(id.to_owned());
            part.value().or(part.label()).unwrap_or_default().to_owned()
        };
        assert_eq!(said("head-part-0"), "Fake", "its agent");
        let folder = dir.0.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(said("head-part-1"), folder, "its folder");
        let in_head = |id: &str| window.find(id.to_owned()).path().contains(&"head".into());
        for id in [
            "session-state",
            "session-toolbar",
            "session-rename",
            "session-done",
            "session-close",
            "session-delete",
        ] {
            assert!(in_head(id), "{id} in the head");
        }
        assert_eq!(window.find("session-toolbar").role(), Some(Role::Toolbar));
        // The content starts under the head's rule.
        let head = window.find("head").bounds();
        let conversation = window.find("session-conversation").bounds();
        assert!(head.origin.y + head.size.height <= conversation.origin.y);
    })
    .unwrap();
}

#[gpui_kit::test]
fn enter_in_the_rename_dialog_saves_the_name(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    start_in_folder(cx, window, &workspace, &dir.0);
    wait_until(cx, window, |window, _| window.try_find("session-rename").is_some());

    click(cx, window, "session-rename");
    wait_until(cx, window, |window, _| window.try_find("rename-input").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("rename-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.press("backspace", cx);
        window.input("Cache the reader", cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("rename-input").is_none());
    wait_until(cx, window, |window, _| tabs_now(window) == ["Cache the reader"]);
}

/// Scrolls the conversation up until it reads the entries before (as a reader would, a wheel
/// turn at a time, stopping once it does), then waits for them and a few frames more.
fn scroll_once_to_the_top(cx: &mut TestAppContext, window: AnyWindowHandle, model: &gpui_kit::Entity<SessionModel>) {
    let before = cx.update(|cx| model.read(cx).windows_read().len());
    for _ in 0..100 {
        let reading = cx.update(|cx| model.read(cx).windows_read().len() > before);
        if reading {
            break;
        }
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.scroll(
                "session-conversation",
                gpui_kit::ScrollDelta::Pixels(point(Pixels::from(0.0), Pixels::from(2000.0))),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    }
    wait_until(cx, window, |_, cx| {
        let model = model.read(cx);
        model.windows_read().len() > before && !model.paging()
    });
    // What the page brought is drawn: a read it would chain shows now.
    for _ in 0..10 {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }
    wait_until(cx, window, |_, cx| !model.read(cx).paging());
}

/// Asserts that session `model`, every one of its `total` entries read, reads nothing more while
/// its panel is drawn again at the top.
fn assert_reads_nothing_more(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    model: &gpui_kit::Entity<SessionModel>,
    total: usize,
) {
    let reads = cx.update(|cx| model.read(cx).windows_read().len());
    for _ in 0..5 {
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }
    cx.update(|cx| {
        let model = model.read(cx);
        assert_eq!(model.entries().len(), total, "every entry read");
        assert!(!model.can_load_before(), "nothing before the first entry");
        assert_eq!(
            model.windows_read().len(),
            reads,
            "no read at the top once all are read"
        );
    });
}

/// Whether entry `seq`'s row is in view.
fn entry_shown(window: &Window, seq: i64) -> bool {
    let names = [
        "message",
        "plan",
        "trace",
        "permission",
        "question",
        "note",
        "compaction",
    ]
    .map(|kind| format!("session-{kind}-{seq}"));
    window.elements().iter().any(|element| {
        element.visible()
            && matches!(element.path().last(), Some(gpui_kit::ElementId::Name(name)) if names.iter().any(|candidate| candidate == name.as_ref()))
    })
}

#[gpui_kit::test]
fn scrolling_up_reads_earlier_entries_without_reading_the_whole_session(cx: &mut TestAppContext) {
    use gargouille_model::agent::Window as Span;

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = engine(cx, &workspace);
    let key = futures::executor::block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();
    // More than two pages: each turn is the prompt, the reply and the agent's steps.
    let mut total = 0;
    for turn in 0.. {
        futures::executor::block_on(engine.prompt_text(key, format!("turn {turn}"))).unwrap();
        if turn % 10 == 9 {
            total = futures::executor::block_on(engine.session(key))
                .unwrap()
                .unwrap()
                .entries
                .len();
            if total > 2 * gargouille::state::TRANSCRIPT_PAGE + 10 {
                break;
            }
        }
    }
    assert!(total > gargouille::state::TRANSCRIPT_PAGE, "{total} entries");

    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    cx.update_window(window, |_, window, cx| window.click(row.clone(), cx))
        .unwrap();
    let model = session_model(cx, &workspace, key);
    wait_until(cx, window, |_, cx| model.read(cx).loaded());
    cx.update(|cx| {
        let model = model.read(cx);
        assert_eq!(
            model.entries().len(),
            gargouille::state::TRANSCRIPT_PAGE,
            "the last page"
        );
        assert_eq!(model.windows_read(), [Span::Last(gargouille::state::TRANSCRIPT_PAGE)]);
    });

    // The reader scrolls up to the top, once: one page before is read, and the entry they saw
    // first stays in view, below it (not the top of the new page, which would read the next).
    let page = gargouille::state::TRANSCRIPT_PAGE;
    let first = cx.update(|cx| model.read(cx).entries().first().unwrap().seq);
    scroll_once_to_the_top(cx, window, &model);
    cx.update(|cx| {
        let model = model.read(cx);
        assert_eq!(
            model.windows_read(),
            [
                Span::Last(page),
                Span::Before {
                    seq: first,
                    count: page
                }
            ],
            "one page for one scroll"
        );
        assert_eq!(model.entries().len(), 2 * page);
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(entry_shown(window, first), "the entry read first stays in view");
    })
    .unwrap();

    // Each scroll to the top reads one page more, until every entry is read.
    for _ in 0..20 {
        let all = cx.update(|cx| model.read(cx).entries().len() == total);
        if all {
            break;
        }
        let before = cx.update(|cx| model.read(cx).windows_read().len());
        scroll_once_to_the_top(cx, window, &model);
        let read = cx.update(|cx| model.read(cx).windows_read().len()) - before;
        assert_eq!(read, 1, "one page for one scroll");
    }
    // Every entry read: the panel, drawn again at the top, reads nothing more.
    assert_reads_nothing_more(cx, window, &model, total);
    // A new turn reads only the entries from the first that changed.
    let before = cx.update(|cx| model.read(cx).windows_read().len());
    futures::executor::block_on(engine.prompt_text(key, "one more".into())).unwrap();
    wait_until(cx, window, |_, cx| model.read(cx).entries().len() > total);
    cx.update(|cx| {
        let reads = &model.read(cx).windows_read()[before..];
        assert!(
            !reads.is_empty() && reads.iter().all(|read| matches!(read, Span::From(seq) if *seq > 0)),
            "{reads:?}"
        );
    });
}

#[gpui_kit::test]
fn the_keyboard_reaches_the_sessions_the_composer_and_a_question(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = engine(cx, &workspace);
    let key = futures::executor::block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-2"));
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());

    // The list: one tab stop; Down opens the session. Its panel's actions show.
    tab_to(cx, window, &"session-rows".into());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("session-rows").role(), Some(Role::ListBox));
        assert!(
            window.find("new-session").visible(),
            "the keyboard sees the panel's actions"
        );
    })
    .unwrap();
    cx.simulate_keystrokes(window, "down");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    // The composer.
    tab_to(cx, window, &"session-composer".into());
    cx.simulate_input(window, "question");
    cx.simulate_keystrokes(window, "enter");
    let model = session_model(cx, &workspace, key);
    let is_question =
        |entry: &gargouille_model::agent::Entry| matches!(entry, gargouille_model::agent::Entry::Question { .. });
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| is_question(&entry.entry))
    });
    let seq = entry_seq(cx, &model, is_question).unwrap();
    // The question's fields and buttons.
    let form = format!("session-question-{seq}");
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&form, "submit")).is_some()
    });
    tab_to(cx, window, &child_of(&form, "decline"));
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| painted(window).contains("declined"));
}

#[gpui_kit::test]
fn an_item_starts_a_session_about_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    // The agents are known.
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    // Its composer names the agent and the item from the start: it cannot change them later.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let composer = gpui_kit::ElementId::from("session-composer");
        let placeholders: Vec<String> = window
            .elements()
            .iter()
            .filter(|element| element.path().contains(&composer))
            .filter_map(|element| element.placeholder().map(str::to_owned))
            .collect();
        assert_eq!(placeholders, ["Ask Fake about acme/widget#1"]);
    })
    .unwrap();
    // Named once the session is read, in the Agents place; it shows in the item's tab, the
    // item beside it.
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let list = shell.sessions().read(cx).list().read(cx);
        list.rows()
            .first()
            .is_some_and(|row| row.title == "Work on acme/widget#1")
    });
    assert_eq!(tabs(cx, window), [("Work on acme/widget#1".to_owned(), true)]);
    assert_eq!(place(cx, window), ["place-inbox"], "the place stays");
    cx.update_window(window, |_, window, _| {
        assert!(in_margin(window, &"item-header".into()), "the item in the margin");
    })
    .unwrap();
    let about = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let row = shell.sessions().read(cx).list().read(cx).rows().first().cloned();
        row.and_then(|row| row.about)
    });
    assert_eq!(about, Some(key(1)));
}

/// The open tab of session `key`.
fn session_panel(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
) -> gpui_kit::Entity<gargouille::pages::sessions::SessionPanel> {
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(key).expect("its tab is open").clone()
    })
}

#[gpui_kit::test]
fn two_answers_back_to_back_each_say_what_refused_them(cx: &mut TestAppContext) {
    use gargouille_model::agent::{PermissionAnswer, QuestionAnswer};

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    // A permission and a question at once.
    send(cx, window, &workspace, key, "permission-wait");
    let (seq, permission) = permission_request(cx, window, &model);
    let (_, question) = question_request(cx, window, &model);
    // An option the agent did not offer, then the question declined, before either is answered.
    let panel = session_panel(cx, &workspace, key);
    cx.update(|cx| {
        panel.update(cx, |panel, cx| {
            panel.answer_permission(permission, PermissionAnswer::Selected("yolo".into()), cx);
            panel.answer_question(question, QuestionAnswer::Decline, cx);
        });
    });
    let alert = child_of(&format!("session-permission-{seq}"), "refused");
    let refused = |window: &Window| {
        window
            .try_find(alert.clone())
            .is_some_and(|alert| alert.label() == Some("\"yolo\" is not one of the options offered"))
    };
    wait_until(cx, window, |window, _| refused(window));
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| {
            matches!(
                &entry.entry,
                gargouille_model::agent::Entry::Question {
                    answer: Some(QuestionAnswer::Decline),
                    ..
                }
            )
        })
    });
    wait_until(cx, window, |window, _| refused(window));

    // The turn is stopped (the composer waits: from the panel): the request is closed, its
    // refusal goes.
    cx.update(|cx| panel.update(cx, |panel, cx| panel.cancel(cx)));
    let answer = child_of(&format!("session-permission-{seq}"), "answer");
    wait_until(cx, window, |window, _| {
        window.try_find(answer.clone()).is_some() && window.find("session-state").label() == Some("Cancelled")
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(alert.clone()).is_none(), "closed: no refusal");
    })
    .unwrap();
}

#[gpui_kit::test]
fn every_tool_calls_body_is_read_however_many_arrive_at_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = engine(cx, &workspace);
    let key = futures::executor::block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();
    futures::executor::block_on(engine.prompt_text(key, "tool first".into())).unwrap();
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    cx.update_window(window, |_, window, cx| window.click(row.clone(), cx))
        .unwrap();
    let panel = session_panel(cx, &workspace, key);
    wait_until(cx, window, |_, cx| panel.read(cx).bodies_read() == 1);

    // Seventy more, read in one go: their bodies are all read.
    for call in 0..70 {
        futures::executor::block_on(engine.prompt_text(key, format!("tool call {call}"))).unwrap();
    }
    wait_until(cx, window, |_, cx| {
        panel.read(cx).model().read(cx).entries().len() >= 142
    });
    wait_until(cx, window, |_, cx| panel.read(cx).bodies_read() == 71);
}

#[gpui_kit::test]
fn the_conversation_does_not_say_it_works_while_it_waits_for_the_user(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "permission-wait");
    let (seq, _) = permission_request(cx, window, &model);
    let (question, _) = question_request(cx, window, &model);
    let option = format!("session-permission-{seq}-option-0");
    let form = format!("session-question-{question}");
    wait_until(cx, window, |window, _| {
        window.try_find(option.clone()).is_some()
            && window.try_find(child_of(&form, "decline")).is_some()
            && window.find("session-state").label() == Some("Needs you")
    });
    let working = |window: &Window| window.try_find(child("session-working", "marker")).is_some();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!working(window), "it waits for the user");
    })
    .unwrap();

    // Both answered: the agent works again, until the turn is stopped.
    cx.update_window(window, |_, window, cx| window.click(option.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(option.clone()).is_none());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(!working(window), "the question still waits");
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.click(child_of(&form, "decline"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() == Some("Running")
    });
    wait_until(cx, window, |window, _| working(window));
    cx.update_window(window, |_, window, cx| {
        window.click(child("session-composer", "stop"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| !working(window));
}

#[gpui_kit::test]
fn a_rows_menu_offers_to_close_only_an_open_session(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = engine(cx, &workspace);
    let start = || {
        futures::executor::block_on(engine.start_session(
            "fake".into(),
            dir.0.clone(),
            gargouille_model::agent::StartOptions::default(),
        ))
        .unwrap()
    };
    let (open, closed) = (start(), start());
    futures::executor::block_on(engine.close_session(closed)).unwrap();
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    let row = |key: SessionKey| format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| {
        window
            .try_find(row(closed))
            .is_some_and(|row| row.label().is_some_and(|label| label.contains("Closed")))
            && window.try_find(row(open)).is_some()
    });
    let menu = |cx: &mut TestAppContext, key: SessionKey| {
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
            window.right_click(row(key), cx);
        })
        .unwrap();
        let items = |window: &Window| {
            window
                .find_all_by_role(Role::MenuItem)
                .iter()
                .filter_map(|item| item.label().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        wait_until(cx, window, |window, _| {
            items(window).iter().any(|item| item == "Rename")
        });
        cx.update_window(window, |_, window, _| items(window)).unwrap()
    };
    let close = "Close the session".to_owned();
    assert!(menu(cx, open).contains(&close));
    assert!(!menu(cx, closed).contains(&close));
}

/// `settings.toml` looking for the user's clones under `roots` only.
fn write_clone_roots(dir: &TempDir, roots: &[&Path]) {
    let roots: Vec<String> = roots.iter().map(|root| format!("'{}'", root.display())).collect();
    std::fs::write(
        dir.0.join("settings.toml"),
        format!("version = 1\n\n[sessions]\nclone_roots = [{}]\n", roots.join(", ")),
    )
    .unwrap();
}

/// Presses Tab (Shift-Tab when `back`) until element `id` has the focus.
#[track_caller]
fn tab_until(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str, back: bool) {
    let id = gpui_kit::ElementId::Name(id.to_owned().into());
    for _ in 0..20 {
        if focused(cx, window, &id) {
            return;
        }
        cx.update_window(window, |_, window, cx| {
            window.press(if back { "shift-tab" } else { "tab" }, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
    panic!("Tab never reached {id:?}");
}

/// The label of the draft's setting `id`.
fn setting_label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Option<String> {
    let id = id.to_owned();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).and_then(|found| found.label().map(str::to_owned))
    })
    .unwrap()
}

/// The same folder, whatever links lead to it.
fn same_folder(one: &Path, other: &Path) -> bool {
    std::fs::canonicalize(one).unwrap() == std::fs::canonicalize(other).unwrap()
}

#[gpui_kit::test]
fn a_turns_end_missed_in_a_flood_of_events_is_read_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let engine = engine(cx, &workspace);
    let start = || {
        futures::executor::block_on(engine.start_session(
            "fake".into(),
            dir.0.clone(),
            gargouille_model::agent::StartOptions::default(),
        ))
        .unwrap()
    };
    let (waiting, busy) = (start(), start());
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    let row = format!("session-row-{}", waiting.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    cx.update_window(window, |_, window, cx| window.click(row.clone(), cx))
        .unwrap();
    let turn = engine.prompt_text(waiting, "wait".into());
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() == Some("Running")
    });

    // While the window does nothing, the turn ends, then another session floods the events: its
    // end is dropped before the window reads it.
    futures::executor::block_on(engine.cancel_turn(waiting)).unwrap();
    futures::executor::block_on(turn).unwrap();
    for turn in 0..60 {
        futures::executor::block_on(engine.prompt_text(busy, format!("turn {turn}"))).unwrap();
    }
    wait_until(cx, window, |window, _| {
        window.find("session-state").label() != Some("Running")
    });
}

/// The header of the open session's background work, above its composer: it folds the list.
fn background_header() -> gpui_kit::ElementId {
    gpui_kit::ElementId::from((child("session-background", "strip"), "header"))
}

/// Unfolds the open session's background work, once it shows, and waits for item `id`
/// (`background-<kind>-<id>`): its name.
fn background_item(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> String {
    wait_until(cx, window, |window, _| window.try_find(background_header()).is_some());
    let open = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(background_header()).expanded()
        })
        .unwrap();
    if open != Some(true) {
        cx.update_window(window, |_, window, cx| window.click(background_header(), cx))
            .unwrap();
    }
    wait_until(cx, window, |window, _| window.try_find(id.to_owned()).is_some());
    label_of(cx, window, id.to_owned())
}

/// A scratch git configuration; a forge, bare `acme/widget` with `main` and pull request 1's head
/// (a commit on top); the user's clone of it.
struct Forge {
    dir: TempDir,
}

impl Forge {
    fn new() -> Self {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.0.join("home")).unwrap();
        std::fs::write(
            dir.0.join("gitconfig"),
            "[init]\n\tdefaultBranch = main\n[user]\n\tname = Test\n\temail = test@example.com\n\
             [protocol \"file\"]\n\tallow = always\n[advice]\n\tdetachedHead = false\n",
        )
        .unwrap();
        let forge = Self { dir };
        let seed = forge.dir.0.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        forge.run(&seed, &["init", "-q"]);
        std::fs::write(seed.join("README.md"), "widget\n").unwrap();
        forge.run(&seed, &["add", "-A"]);
        forge.run(&seed, &["commit", "-qm", "first"]);
        let bare = forge.bare();
        std::fs::create_dir_all(&bare).unwrap();
        forge.run(&bare, &["init", "-q", "--bare"]);
        forge.run(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
        std::fs::write(seed.join("fix.txt"), "the fix\n").unwrap();
        forge.run(&seed, &["add", "-A"]);
        forge.run(&seed, &["commit", "-qm", "the fix"]);
        forge.run(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/pull/1/head"]);
        let url = format!("{}acme/widget.git", forge.base_url());
        forge.run(&forge.dir.0, &["clone", "-q", &url, "clone"]);
        forge
    }

    /// What keeps the user's git configuration out.
    fn environment(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".into(), self.dir.0.join("home").display().to_string()),
            (
                "GIT_CONFIG_GLOBAL".into(),
                self.dir.0.join("gitconfig").display().to_string(),
            ),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ]
    }

    /// Runs git in `dir`; what it printed.
    fn run(&self, dir: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .envs(self.environment())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn bare(&self) -> PathBuf {
        self.dir.0.join("remote").join("acme").join("widget.git")
    }

    fn clone(&self) -> PathBuf {
        self.dir.0.join("clone")
    }

    /// Where its repositories are: a `file://` URL ending with `/`.
    fn base_url(&self) -> String {
        let path = self.dir.0.join("remote").display().to_string().replace('\\', "/");
        if path.starts_with('/') {
            format!("file://{path}/")
        } else {
            format!("file:///{path}/")
        }
    }
}

/// [`open_on_forge`], `before` given the app's folder and the fake source before the window
/// opens: to write `settings.toml`, to list repositories; the agent's command it gives, else the
/// fake agent.
fn open_on_forge_with(
    cx: &mut TestAppContext,
    forge: &Forge,
    entries: Vec<FeedEntry>,
    args: &[&str],
    before: impl FnOnce(&TempDir, &Fake) -> Option<String>,
) -> (TempDir, Arc<Fake>, AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let command = before(&dir, &fake).unwrap_or_else(|| fake_agent().display().to_string());
    *fake.entries.lock().unwrap() = entries;
    *fake.git_base.lock().unwrap() = Some(forge.base_url());
    let mut file = gargouille_engine::AgentsFile::open(&dir.0.join("agents.toml")).unwrap();
    file.set_agent(&gargouille_engine::NewAgent {
        id: "fake".into(),
        name: "Fake".into(),
        command,
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: forge.environment(),
    })
    .unwrap();
    file.set_default(Some("fake")).unwrap();
    file.save().unwrap();
    // The agent runs git in its worktree: the resolved `PATH` it starts with holds git's
    // directory, besides the test's own `bin`.
    let mut setup = Arc::try_unwrap(setup_with_git(&dir, &fake, SOURCES, forge.environment()))
        .unwrap_or_else(|_| unreachable!("only held here"));
    let git = gargouille_platform::find_program("git").expect("git, for the forge");
    let path = std::env::join_paths([dir.0.join("bin"), git.parent().unwrap().to_owned()]).unwrap();
    setup.programs = Programs::fixed(ProgramPath::new(path, None));
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    (dir, fake, window, workspace)
}
