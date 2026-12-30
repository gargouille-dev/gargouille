//! A session's background work and its sub-agents.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use super::{background_header, background_item, session_panel};
use crate::support::{
    Fake, SOURCES, TempDir, child, child_of, find_entry, open_workspace, painted, permission_request, question_request,
    send, session_model, setup, shown, start_in_folder, subagents_of, tab_to, wait_until, write_agents,
};

/// Gives the fake agent, which waits for `file`, what it is to read there: the file comes with its
/// content, never empty first.
fn answer(file: &std::path::Path, content: &str) {
    let written = file.with_extension("written");
    std::fs::write(&written, content).unwrap();
    std::fs::rename(&written, file).unwrap();
}

#[gpui_kit::test]
fn background_work_shows_above_the_composer_folded_and_a_terminal_is_stopped_and_its_output_read(
    cx: &mut TestAppContext,
) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    // A tool call that goes on paused, which may be cancelled: folded, the strip counts it.
    send(cx, window, &workspace, key, "background-tool");
    wait_until(cx, window, |window, _| window.try_find(background_header()).is_some());
    cx.update_window(window, |_, window, _| {
        let strip = window.find("session-background");
        assert!(
            strip.path().contains(&"session-panel".into()),
            "in the session's tab, not in the details"
        );
        let header = window.find(background_header());
        assert_eq!(header.expanded(), Some(false), "folded by default");
        assert!(painted(window).contains("1 running"));
        assert!(window.try_find("background-tool-watch-1").is_none());
        let composer = window.find("session-composer").bounds();
        assert!(header.bounds().origin.y < composer.origin.y, "above the composer");
    })
    .unwrap();
    assert_eq!(background_item(cx, window, "background-tool-watch-1"), "Watch the logs");
    cx.update_window(window, |_, window, _| {
        assert!(painted(window).contains("Paused"), "says where it stands");
    })
    .unwrap();
    assert!(shown(cx, window, child("background-tool-watch-1", "stop")));

    // A terminal, which may be stopped; its output is read once it is opened.
    send(cx, window, &workspace, key, "background-terminal");
    let terminal = "background-terminal-term-2";
    assert_eq!(background_item(cx, window, terminal), "npm run dev");
    wait_until(cx, window, |window, _| painted(window).contains("2 running"));
    cx.update_window(window, |_, window, _| {
        assert!(!painted(window).contains("ready"), "not read before it is opened");
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.click(child(terminal, "output"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(child(terminal, "text")).is_some()
    });
    cx.update_window(window, |_, window, _| {
        let output = window.find(child(terminal, "text"));
        assert_eq!(output.role(), Some(Role::Log));
        assert_eq!(output.label(), Some("Output of npm run dev"));
        let text = painted(window);
        assert!(
            text.contains("ready ☕"),
            "a character split between two chunks is whole: {text}"
        );
        assert!(!text.contains('\r'), "a carriage return is not drawn: {text:?}");
    })
    .unwrap();

    // Stopped: its exit confirms, and the list no longer names it.
    cx.update_window(window, |_, window, cx| window.click(child(terminal, "stop"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(terminal).is_none());
    let exit = find_entry(cx, &model, |entry| match entry {
        gargouille_model::agent::Entry::Terminal(terminal) if terminal.id == "term-2" => terminal.exit.clone(),
        _ => None,
    });
    assert_eq!(exit.unwrap().1.signal.as_deref(), Some("SIGTERM"));
    let panel = session_panel(cx, &workspace, key);
    cx.update(|cx| {
        assert_eq!(
            panel.read(cx).background().read(cx).outputs_open(),
            0,
            "the output of a terminal no longer listed is let go"
        );
    });

    // The tool call cancelled too: nothing runs, nothing shows.
    cx.update_window(window, |_, window, cx| {
        window.click(child("background-tool-watch-1", "stop"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-background").is_none());
}

#[gpui_kit::test]
fn no_background_work_shows_no_strip(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "hello");
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    assert!(!shown(cx, window, "session-background"), "not reported");
    send(cx, window, &workspace, key, "background-empty");
    wait_until(cx, window, |_, cx| {
        model.read(cx).background().is_some_and(<[_]>::is_empty)
    });
    assert!(!shown(cx, window, "session-background"), "nothing runs");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let conversation = window.find("session-conversation").bounds();
        let composer = window.find("session-composer").bounds();
        assert_eq!(
            composer.origin.y,
            conversation.origin.y + conversation.size.height,
            "no gap left above the composer"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn stop_clicked_twice_cancels_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);

    send(cx, window, &workspace, key, "background-tool");
    assert_eq!(background_item(cx, window, "background-tool-watch-1"), "Watch the logs");
    // A second click while the first cancel is on its way: the agent is asked once (asked
    // twice, it refuses the second, the item being cancelled already).
    cx.update_window(window, |_, window, cx| {
        window.click(child("background-tool-watch-1", "stop"), cx);
        window.click(child("background-tool-watch-1", "stop"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-background").is_none());
    send(cx, window, &workspace, key, "hello");
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    assert!(
        !shown(cx, window, "session-background-problem"),
        "no refusal of a second cancel"
    );
}

/// Stop of `row` as drawn: its label, whether it is disabled, and the row's description.
fn stop_of(cx: &mut TestAppContext, window: AnyWindowHandle, row: &'static str) -> (String, bool, Option<String>) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let stop = window.find(child(row, "stop"));
        let described = window.find(row).description().map(ToOwned::to_owned);
        (
            stop.label().unwrap_or_default().to_owned(),
            stop.disabled() == Some(true),
            described,
        )
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_stop_on_its_way_is_busy_until_it_is_done(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let go = dir.0.join("go");

    // The agent holds the cancel until `go` exists.
    send(
        cx,
        window,
        &workspace,
        key,
        &format!("background-tool {}", go.display()),
    );
    assert_eq!(background_item(cx, window, "background-tool-watch-1"), "Watch the logs");
    assert_eq!(
        stop_of(cx, window, "background-tool-watch-1"),
        ("Stop".to_owned(), false, None)
    );
    cx.update_window(window, |_, window, cx| {
        window.click(child("background-tool-watch-1", "stop"), cx);
    })
    .unwrap();
    assert_eq!(
        stop_of(cx, window, "background-tool-watch-1"),
        ("Stopping…".to_owned(), true, Some("Stopping…".to_owned())),
        "busy while its cancel is on its way"
    );

    answer(&go, "go");
    wait_until(cx, window, |window, _| window.try_find("session-background").is_none());
    assert!(!shown(cx, window, "session-background-problem"));
}

#[gpui_kit::test]
fn a_refused_stop_is_offered_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let go = dir.0.join("go");

    send(
        cx,
        window,
        &workspace,
        key,
        &format!("background-tool {}", go.display()),
    );
    assert_eq!(background_item(cx, window, "background-tool-watch-1"), "Watch the logs");
    cx.update_window(window, |_, window, cx| {
        window.click(child("background-tool-watch-1", "stop"), cx);
    })
    .unwrap();
    assert!(stop_of(cx, window, "background-tool-watch-1").1, "busy");

    answer(&go, "refuse");
    wait_until(cx, window, |window, _| {
        window.try_find("session-background-problem").is_some()
    });
    assert_eq!(
        stop_of(cx, window, "background-tool-watch-1"),
        ("Stop".to_owned(), false, None),
        "the refusal said, Stop is offered again"
    );
}

#[gpui_kit::test]
fn an_acp_v1_agent_shows_no_background_work(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);

    // Not a prompt of ACP v1's: the usual answer.
    send(cx, window, &workspace, key, "background-terminal");
    wait_until(cx, window, |window, _| {
        painted(window).contains("Hello, world") && window.try_find("session-details").is_some()
    });
    assert!(!shown(cx, window, "session-background"));
}

#[gpui_kit::test]
fn a_sub_agents_question_is_answered_from_its_tab_and_reaches_the_agent(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "subagent-ask");
    let child_key = subagents_of(cx, window, &workspace, key, 1)[0].key;
    let row = format!("subagent-{}", child_key.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    cx.update_window(window, |_, window, _| {
        assert!(
            window
                .find(row.clone())
                .label()
                .unwrap_or_default()
                .starts_with("Asker"),
            "named by its parent"
        );
        assert!(
            window.try_find(child_of(&row, "cancel")).is_none(),
            "its parent does not say it may be cancelled"
        );
        assert!(
            window.try_find(format!("session-row-{}", child_key.0)).is_none(),
            "the list holds the top level only"
        );
    })
    .unwrap();

    // The keyboard reaches it; Enter opens it in a tab.
    tab_to(cx, window, &row.clone().into());
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).shell().unwrap().read(cx).active_session() == Some(child_key)
    });
    let child_model = session_model(cx, &workspace, child_key);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(child("session-composer", "reason")).is_some(),
            "it takes no prompt"
        );
        assert!(window.try_find("session-close").is_none());
        assert!(window.try_find("session-delete").is_none());
        assert!(window.try_find("session-cancel-subagent").is_none());
        assert!(painted(window).contains("Asker"), "what it asks is its own");
    })
    .unwrap();

    // Its permission, then its question, answered in its tab.
    let (seq, _) = permission_request(cx, window, &child_model);
    let option = format!("session-permission-{seq}-option-0");
    wait_until(cx, window, |window, _| window.try_find(option.clone()).is_some());
    cx.update_window(window, |_, window, cx| window.click(option.clone(), cx))
        .unwrap();
    let (question, _) = question_request(cx, window, &child_model);
    let form = format!("session-question-{question}");
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&form, "decline")).is_some()
    });
    cx.update_window(window, |_, window, cx| window.click(child_of(&form, "decline"), cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| {
            matches!(
                &entry.entry,
                gargouille_model::agent::Entry::Message { text, .. }
                    if text == "child permission selected allow, question declined"
            )
        })
    });
}

#[gpui_kit::test]
fn a_sub_agent_is_cancelled_only_when_its_parent_says_it_may_be(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    send(cx, window, &workspace, key, "subagent-wait");
    let children = subagents_of(cx, window, &workspace, key, 2);
    let id = |title: &str| {
        let child = children
            .iter()
            .find(|child| child.subagent.as_ref().and_then(|subagent| subagent.title.as_deref()) == Some(title))
            .unwrap();
        format!("subagent-{}", child.key.0)
    };
    let (cancellable, other) = (id("Cancellable"), id("Not cancellable"));
    let cancel = |row: &str| child_of(row, "cancel");
    wait_until(cx, window, |window, _| {
        window.try_find(cancel(&cancellable)).is_some() && window.try_find(other.clone()).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find(cancel(&other)).is_none(), "not allowed");
        assert_eq!(window.find(cancel(&cancellable)).label(), Some("Cancel Cancellable"));
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.click(cancel(&cancellable), cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| {
            matches!(
                &entry.entry,
                gargouille_model::agent::Entry::Message { text, .. } if text.starts_with("child cancelled")
            )
        })
    });
    // No longer running: no cancel.
    wait_until(cx, window, |window, _| window.try_find(cancel(&cancellable)).is_none());
}

#[gpui_kit::test]
fn the_sub_agents_at_work_are_above_the_composer_until_done_opened_or_written_after(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let card = "session-subagents-card";

    // The turn is over at once: the card stays, its sub-agents still at work.
    send(cx, window, &workspace, key, "subagent-team");
    wait_until(cx, window, |window, _| painted(window).contains("The team works"));
    let children = subagents_of(cx, window, &workspace, key, 7);
    let row = |at: usize| format!("session-subagent-{}", children[at].key.0);
    wait_until(cx, window, |window, _| {
        painted(window).contains("1 needs you · 4 running · 1 failed · 1 done")
    });
    cx.update_window(window, |_, window, _| {
        // The one that waits is in sight, in the order they started; the rest behind the button.
        let top = |at: usize| window.find(row(at)).bounds().top();
        assert!(top(0) < top(1) && top(1) < top(4));
        for hidden in [2, 3, 5, 6] {
            assert!(window.try_find(row(hidden)).is_none(), "{hidden}");
        }
        assert_eq!(window.find(row(4)).label(), Some("Publish a draft, Needs you"));
        assert_eq!(window.find(child(card, "more")).label(), Some("+3 more"));
        assert!(painted(window).contains("Follow one"), "the step it is on");
        assert_eq!(
            window.find(child_of(&row(0), "plan")).label(),
            Some("Read the cache: 1 of 3 steps done")
        );
        assert!(window.try_find("session-background").is_none(), "nowhere twice");
    })
    .unwrap();

    // The failed one keeps its row until opened, in a tab of its own.
    cx.update_window(window, |_, window, cx| window.click(child(card, "more"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(row(6)).is_some());
    cx.update_window(window, |_, window, cx| {
        assert!(painted(window).contains("Out of credit"), "why it failed");
        window.click(row(6), cx);
    })
    .unwrap();
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).shell().unwrap().read(cx).active_session() == Some(children[6].key)
    });
    let shell = cx.update(|cx| workspace.read(cx).shell().unwrap().clone());
    cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_session(key, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        painted(window).contains("1 needs you · 4 running · 1 done")
    });
    assert!(!shown(cx, window, row(6)), "seen");

    // Every one done: no card, and the details still list them all.
    send(cx, window, &workspace, key, "subagent-team-done");
    wait_until(cx, window, |window, _| painted(window).contains("The team is done"));
    wait_until(cx, window, |window, _| window.try_find(card).is_none());
    for child in &children {
        assert!(shown(cx, window, format!("subagent-{}", child.key.0)));
    }
}
