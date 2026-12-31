//! How a session starts: a draft's first message, where it runs, what a failure leaves.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::agent::SessionKey;
use gargouille_model::{ItemKey, Reason};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use super::{Forge, open_on_forge_with, same_folder, setting_label, tab_until, write_clone_roots};
use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, checked_items, chip_in, choose_in_menu, click, click_labelled, close_menu,
    draft_text, engine, entry, fake_agent, field_focused, focused, key, labels, menu_items, open_draft, open_workspace,
    painted, row_id, send, send_draft, setup, tab_to_field, tabs, user_messages, wait_start_failed, wait_until,
    write_agents, write_named_agents,
};
#[cfg(unix)]
use crate::support::{field_value, open_items_with, send_from_start, slow_agent};

/// What the window's engine stores, and what Gargouille made for sessions: nothing, for a
/// draft. Its agent writes its pid to `pids` when it starts.
fn nothing_started(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>, dir: &TempDir, pids: &Path) {
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let sessions = futures::executor::block_on(engine(cx, workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "no session stored");
    let made = std::fs::read_dir(dir.0.join("sessions")).map_or(0, Iterator::count);
    assert_eq!(made, 0, "no folder made");
    assert!(!pids.exists(), "no agent started");
}

#[gpui_kit::test]
fn new_session_opens_a_draft_at_once_and_closing_it_leaves_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let pids = dir.0.join("agent-pids");
    write_agents(&dir, &["--pid-file", &pids.display().to_string()]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());

    open_draft(cx, window, &workspace);
    assert_eq!(tabs(cx, window), [("New session".to_owned(), true)]);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("draft-agent").label(), Some("Agent: Fake"));
    })
    .unwrap();
    nothing_started(cx, &workspace, &dir, &pids);

    // Closed before its first message: nothing was made, nothing is left.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    nothing_started(cx, &workspace, &dir, &pids);

    // With nothing open, the centre's button opens one too.
    click(cx, window, "center-none-start");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("draft-panel").is_some());
        assert!(
            window
                .try_find(gpui_kit::ElementId::from(("dialog-action", 0usize)))
                .is_none(),
            "no form"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_drafts_first_message_starts_its_session_in_a_scratch_folder_in_the_same_tab(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);

    send_draft(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    assert!(
        field_focused(cx, window, "session-composer"),
        "the focus follows into the session's composer"
    );
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("its tab shows the session");
    assert_eq!(tabs(cx, window).len(), 1, "the draft's tab became the session's");
    let summary = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| summary.key == key)
        .unwrap();
    assert_eq!(summary.agent, "fake", "the default agent");
    assert_eq!(
        summary.folder.parent(),
        Some(dir.0.join("sessions").as_path()),
        "a new scratch folder"
    );
    let mut sent = Vec::new();
    for _ in 0..300 {
        sent = user_messages(cx, &workspace, key);
        if !sent.is_empty() {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(sent, ["hello"]);
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
}

#[gpui_kit::test]
fn a_drafts_first_message_that_fails_keeps_its_text_and_leaves_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let pids = dir.0.join("agent-pids");
    // The agent starts, then fails before any session.
    write_agents(&dir, &["--fail-initialize", "--pid-file", &pids.display().to_string()]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);

    send_draft(cx, window, "keep this");
    wait_start_failed(cx, window);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("session-panel").is_none(), "still a draft");
        assert!(!window.find_all_by_role(Role::Alert).is_empty(), "why is said at once");
    })
    .unwrap();
    assert_eq!(draft_text(cx, &workspace), "keep this", "the text stays");
    let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "no session stored");
    let made = std::fs::read_dir(dir.0.join("sessions")).map_or(0, Iterator::count);
    assert_eq!(made, 0, "its folder removed");
    agents_ended(&pids);
}

/// The choices of the workplace picker open: their accessible names, in order.
fn workplace_choices(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .filter_map(|option| option.label().map(str::to_owned))
            .collect()
    })
    .unwrap()
}

/// The draft's place picker opened from the keyboard, `typed` written in its field, once its
/// choices are read: what it lists then.
fn find_workplace(cx: &mut TestAppContext, window: AnyWindowHandle, typed: &str, wanted: usize) -> Vec<String> {
    tab_until(cx, window, "draft-place", false);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    // Nothing typed: the scratch folder and the clones, once looked for.
    let mut listed = Vec::new();
    wait_until(cx, window, |window, _| {
        listed = window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .filter_map(|option| option.label().map(str::to_owned))
            .collect();
        listed.len() >= wanted
    });
    if typed.is_empty() {
        return listed;
    }
    cx.update_window(window, |_, window, cx| window.input(typed, cx))
        .unwrap();
    cx.run_until_parked();
    workplace_choices(cx, window)
}

/// Back in the draft's field, sends `message`; the session its tab then shows.
fn send_draft_from_settings(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    message: &str,
) -> SessionKey {
    tab_to_field(cx, window, "draft-composer");
    send_draft(cx, window, message);
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("its tab shows the session")
}

#[gpui_kit::test]
fn a_clone_found_from_the_keyboard_is_where_the_drafts_session_starts_in_a_new_worktree(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    // A clone of no connection's repository too.
    std::fs::create_dir_all(roots.0.join("notes")).unwrap();
    forge.run(&roots.0.join("notes"), &["init", "-q"]);
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, _| {
        write_clone_roots(dir, &[&roots.0]);
        None
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    assert_eq!(setting_label(cx, window, "draft-agent").as_deref(), Some("Agent: Fake"));
    let agent_buttons = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Button)
                .into_iter()
                .filter(|button| button.label().is_some_and(|label| label.contains("Fake")))
                .count()
        })
        .unwrap();
    assert_eq!(
        agent_buttons, 1,
        "the agent once, as the first setting: not in the composer too"
    );
    assert_eq!(
        setting_label(cx, window, "draft-place").as_deref(),
        Some("Where it runs: Scratch folder"),
        "a scratch folder until another is chosen"
    );
    assert_eq!(
        setting_label(cx, window, "draft-worktree"),
        None,
        "no worktree for a scratch folder"
    );

    let widget = roots.0.join("widget").display().to_string();
    let notes = roots.0.join("notes").display().to_string();
    assert_eq!(
        find_workplace(cx, window, "", 3),
        [
            "Scratch folder, a new empty folder, current".to_owned(),
            format!("notes, in {notes}"),
            format!("acme/widget, in {widget}"),
        ],
        "the scratch folder, then the clones (by path)"
    );
    // Found by its name, whatever its case.
    cx.update_window(window, |_, window, cx| window.input("WIDG", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(workplace_choices(cx, window), [format!("acme/widget, in {widget}")]);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert!(workplace_choices(cx, window).is_empty(), "the choice closes the list");
    assert!(
        focused(cx, window, &gpui_kit::ElementId::from("draft-place")),
        "the focus back on its button"
    );
    assert_eq!(
        setting_label(cx, window, "draft-place").as_deref(),
        Some("Where it runs: acme/widget")
    );
    assert_eq!(
        setting_label(cx, window, "draft-worktree").as_deref(),
        Some("Worktree: New worktree"),
        "a new worktree, unless the user says"
    );

    let key = send_draft_from_settings(cx, window, &workspace, "hello");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("it works in git");
    assert!(
        same_folder(&worktree.clone, &roots.0.join("widget")),
        "a worktree of the clone chosen"
    );
    assert!(worktree.created, "a new worktree");
    assert!(!same_folder(&worktree.path, &worktree.clone), "not the clone itself");
    assert_eq!(worktree.repository, "acme/widget");
}

/// A session started from nothing in a repository reads `#2` there, as one about an item reads it
/// in its item's (#1012); an item linked to it later changes nothing.
#[gpui_kit::test]
fn a_session_with_no_item_reads_bare_references_in_the_repository_chosen(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    let entries = vec![entry(2, Reason::Author)];
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, entries, &[], |dir, _| {
        write_clone_roots(dir, &[&roots.0]);
        None
    });
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    open_draft(cx, window, &workspace);
    find_workplace(cx, window, "widget", 2);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    let session = send_draft_from_settings(cx, window, &workspace, "hello");
    let widget = gargouille_model::Container::from(key(2));
    let home = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = workspace.read(cx).shell().unwrap().read(cx);
            let panel = shell.session_panel(session).unwrap().read(cx);
            panel.model().read(cx).home().cloned()
        })
    };
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    send(cx, window, &workspace, session, "/echo See #2");
    wait_until(cx, window, |window, _| {
        chip_in(window, "session-text-", "acme/widget#2")
    });
    assert_eq!(home(cx), Some(widget.clone()));

    // An item of another repository linked since: what `#2` means stays.
    let elsewhere = ItemKey::change("fake", "example.com", "acme/gadget", 9);
    futures::executor::block_on(engine(cx, &workspace).link_item(session, elsewhere)).unwrap();
    send(cx, window, &workspace, session, "/echo Again #2");
    wait_until(cx, window, |window, _| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .filter(|node| node.label().is_some_and(|label| label.starts_with("acme/widget#2, ")))
            .count()
            >= 2
    });
    assert_eq!(home(cx), Some(widget));
}

/// Started with items of several repositories, no telling which one `#2` means: it stays text,
/// though Gargouille has an item of that number (#1012).
#[gpui_kit::test]
fn a_session_with_several_repositories_reads_no_bare_reference(cx: &mut TestAppContext) {
    use gargouille_model::agent::StartOptions;

    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    let session = futures::executor::block_on(engine(cx, &workspace).start_session(
        "fake".into(),
        dir.0.clone(),
        StartOptions {
            links: vec![key(1), ItemKey::change("fake", "example.com", "acme/gadget", 9)],
            ..StartOptions::default()
        },
    ))
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());

    // Its link names it; the bare number beside it does not.
    send(
        cx,
        window,
        &workspace,
        session,
        "/echo See #2 and https://example.com/acme/widget/pull/1",
    );
    wait_until(cx, window, |window, _| {
        chip_in(window, "session-text-", "acme/widget#1")
    });
    let named = cx
        .update_window(window, |_, window, _| chip_in(window, "session-text-", "acme/widget#2"))
        .unwrap();
    assert!(!named, "a bare number is not guessed");
}

/// What the head's parts say, in order.
fn head_parts(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        (0..)
            .map_while(|at| window.try_find(format!("head-part-{at}")))
            .map(|part| part.value().or(part.label()).unwrap_or_default().to_owned())
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_drafts_head_says_its_agent_and_where_it_will_run_as_a_sessions_does(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, _| {
        write_clone_roots(dir, &[&roots.0]);
        None
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    // No empty row under the tabs (#800): its agent and its scratch folder.
    assert_eq!(head_parts(cx, window), ["Fake", "Scratch folder"]);

    find_workplace(cx, window, "widget", 2);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(head_parts(cx, window), ["Fake", "acme/widget", "New worktree"]);
    let items = menu_items(cx, window, "draft-worktree");
    choose_in_menu(cx, window, &items, "Local");
    wait_until(cx, window, |window, _| {
        window.find("draft-worktree").label() == Some("Worktree: Local")
    });
    assert_eq!(
        head_parts(cx, window),
        ["Fake", "acme/widget", "The clone itself"],
        "as the session's head will say it"
    );
}

#[gpui_kit::test]
fn local_runs_the_drafts_session_in_the_clone_itself(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, _| {
        write_clone_roots(dir, &[&roots.0]);
        None
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    find_workplace(cx, window, "widget", 2);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();

    let items = menu_items(cx, window, "draft-worktree");
    assert_eq!(labels(&items), ["New worktree", "Local"]);
    assert_eq!(checked_items(cx, window), ["New worktree"]);
    choose_in_menu(cx, window, &items, "Local");
    wait_until(cx, window, |window, _| {
        window.find("draft-worktree").label() == Some("Worktree: Local")
    });

    let key = send_draft_from_settings(cx, window, &workspace, "hello");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("it works in git");
    assert!(
        same_folder(&worktree.path, &roots.0.join("widget")),
        "in the clone itself"
    );
    assert!(!worktree.created, "no worktree made");
}

#[gpui_kit::test]
fn a_clone_of_no_connections_repository_runs_the_session_in_its_folder(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    std::fs::create_dir_all(roots.0.join("notes")).unwrap();
    forge.run(&roots.0.join("notes"), &["init", "-q"]);
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, _| {
        write_clone_roots(dir, &[&roots.0]);
        None
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    find_workplace(cx, window, "notes", 2);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    // Gargouille's git reaches no repository of it: no worktree of its own.
    assert_eq!(
        setting_label(cx, window, "draft-worktree").as_deref(),
        Some("Worktree: Local")
    );
    let items = menu_items(cx, window, "draft-worktree");
    let new = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::MenuItem)
                .into_iter()
                .find(|item| item.label().is_some_and(|label| label.starts_with("New worktree")))
                .map(|item| item.disabled())
        })
        .unwrap();
    assert_eq!(
        new,
        Some(Some(true)),
        "a new worktree can't be chosen: {:?}",
        labels(&items)
    );
    close_menu(cx, window);

    let key = send_draft_from_settings(cx, window, &workspace, "hello");
    let summary = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| summary.key == key)
        .unwrap();
    assert!(same_folder(&summary.folder, &roots.0.join("notes")), "in its folder");
    assert_eq!(
        futures::executor::block_on(engine(cx, &workspace).worktree(key)).unwrap(),
        None,
        "not in git"
    );
}

#[gpui_kit::test]
fn a_forge_repository_not_cloned_is_cloned_under_the_clone_root_when_the_drafts_first_message_is_sent(
    cx: &mut TestAppContext,
) {
    let forge = Forge::new();
    // Where the user keeps their clones: none of acme/widget there yet.
    let roots = TempDir::new();
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, fake| {
        write_clone_roots(dir, &[&roots.0]);
        // The fake connection lists it.
        *fake.repositories.lock().unwrap() = vec!["acme/widget".into()];
        None
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    // What is not cloned shows once something is typed.
    assert_eq!(
        find_workplace(cx, window, "", 1),
        ["Scratch folder, a new empty folder, current"]
    );
    // Under the clone root, by its forge (the fake one has no host: its connection).
    let destination = roots.0.join("fake").join("acme").join("widget");
    cx.update_window(window, |_, window, cx| window.input("widget", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find_all_by_role(Role::ListBoxOption).len() == 1
    });
    assert_eq!(
        workplace_choices(cx, window),
        [format!("Clone acme/widget into {}", destination.display())],
        "the connection's repository, and where it would be cloned"
    );
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        setting_label(cx, window, "draft-place").as_deref(),
        Some("Where it runs: acme/widget")
    );
    assert_eq!(
        setting_label(cx, window, "draft-worktree").as_deref(),
        Some("Worktree: New worktree")
    );
    assert!(!destination.exists(), "nothing cloned before the first message");

    tab_to_field(cx, window, "draft-composer");
    send_draft(cx, window, "hello");
    // In the chat at once, what it will do under it: all known from the first moment.
    let steps = start_steps(cx, window);
    assert_eq!(steps.len(), 3, "{steps:?}");
    assert!(steps[0].contains("acme/widget"), "it is cloned: {steps:?}");
    assert!(steps[1].contains("a worktree"), "{steps:?}");
    assert!(steps[2].contains("Fake"), "{steps:?}");
    assert_eq!(
        draft_text(cx, &workspace),
        "",
        "the message left the field for the chat"
    );
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("its tab shows the session");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("it works in git");
    assert!(
        same_folder(&worktree.clone, &destination),
        "cloned under the clone root"
    );
    assert!(worktree.created, "in a new worktree of the clone");
    let clones = futures::executor::block_on(engine(cx, &workspace).local_clones(false)).unwrap();
    assert!(
        clones.iter().any(|clone| same_folder(&clone.path, &destination)),
        "the new clone is among the user's"
    );
}

/// While its session starts, where it runs is decided: its settings are gone with the form, its
/// head says them, and the session starts where the message was sent for.
#[cfg(unix)]
#[gpui_kit::test]
fn the_drafts_settings_hold_while_its_session_starts(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, _| {
        write_clone_roots(dir, &[&roots.0]);
        // An agent slow to start: the session starts for a while.
        Some(slow_agent(dir, &dir.0.join("agent-pids"), "2"))
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    find_workplace(cx, window, "widget", 2);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    tab_to_field(cx, window, "draft-composer");
    send_draft(cx, window, "hello");
    cx.run_until_parked();

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for id in ["draft-agent", "draft-place", "draft-worktree"] {
            assert!(window.try_find(id).is_none(), "{id} is not offered meanwhile");
        }
    })
    .unwrap();
    assert_eq!(
        head_parts(cx, window),
        ["Fake", "acme/widget", "New worktree"],
        "its head says where the message was sent for"
    );
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("its tab shows the session");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("it works in git");
    assert!(same_folder(&worktree.clone, &roots.0.join("widget")));
}

#[gpui_kit::test]
fn a_repository_that_cannot_be_cloned_keeps_the_message_and_leaves_nothing(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    let (_dir, _fake, window, workspace) = open_on_forge_with(cx, &forge, Vec::new(), &[], |dir, fake| {
        write_clone_roots(dir, &[&roots.0]);
        // Listed, but not at the forge.
        *fake.repositories.lock().unwrap() = vec!["acme/missing".into()];
        None
    });
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    find_workplace(cx, window, "", 1);
    cx.update_window(window, |_, window, cx| window.input("missing", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find_all_by_role(Role::ListBoxOption).len() == 1
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let said = window
            .elements()
            .iter()
            .filter(|element| element.path().contains(&gpui_kit::ElementId::from("workplace-nothing")))
            .filter_map(|element| element.label().map(str::to_owned))
            .collect::<Vec<_>>();
        assert!(
            said.iter().any(|said| said.contains("No clone matches “missing”")),
            "said over what is left to clone: {said:?}"
        );
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();

    tab_to_field(cx, window, "draft-composer");
    send_draft(cx, window, "keep this");
    wait_start_failed(cx, window);
    let steps = start_steps(cx, window);
    assert_eq!(steps.len(), 1, "none after the one that failed: {steps:?}");
    assert!(
        steps[0].starts_with("Couldn't clone acme/missing, failed, "),
        "{steps:?}"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("session-panel").is_none(), "still a draft");
        assert!(
            window
                .find_all_by_role(Role::Alert)
                .into_iter()
                .any(|why| why.label().is_some_and(|why| why.starts_with("Git: "))),
            "why, in git's words"
        );
        assert!(
            window.find("draft-place").disabled() != Some(true),
            "all can be changed"
        );
    })
    .unwrap();
    assert_eq!(draft_text(cx, &workspace), "keep this", "the text stays");
    let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "no session stored");
    assert_eq!(
        std::fs::read_dir(&roots.0).unwrap().count(),
        0,
        "nothing left under the clone root"
    );
}

/// The steps of the start shown, as they are named, in order.
fn start_steps(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let states = [", to do", ", running", ", done", ", failed", ", stopped"];
        window
            .find_all_by_role(Role::ListItem)
            .into_iter()
            .filter_map(|step| step.label().map(str::to_owned))
            .filter(|step| states.iter().any(|state| step.contains(state)))
            .collect()
    })
    .unwrap()
}

/// Waits until nothing is left of a start: no agent running, no session, no folder.
#[cfg(unix)]
fn nothing_left(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>, dir: &TempDir, pids: &Path) {
    agents_ended(pids);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let sessions = futures::executor::block_on(engine(cx, workspace).sessions()).unwrap();
        let made = std::fs::read_dir(dir.0.join("sessions")).map_or(0, Iterator::count);
        if sessions.is_empty() && made == 0 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "a session or its folder stays");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until a slow agent runs: it wrote its pid.
#[cfg(unix)]
fn agent_runs(cx: &mut TestAppContext, pids: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(pids).unwrap_or_default().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the agent never started");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Every agent process whose pid is in `pids` ended (within 5 s). Not on Linux: assumed.
fn agents_ended(pids: &Path) {
    let pids = std::fs::read_to_string(pids).unwrap_or_default();
    let ended = |pid: &str| {
        !cfg!(target_os = "linux")
            || std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
                stat.rsplit_once(')')
                    .is_some_and(|(_, rest)| matches!(rest.trim_start().chars().next(), Some('Z' | 'X')))
            })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !pids.lines().all(ended) {
        assert!(std::time::Instant::now() < deadline, "an agent still runs: {pids}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// While its session starts, a draft shows its message and its steps in the chat, and Enter sends
/// nothing more; what the user writes meanwhile stays, and follows into the session's composer,
/// where the steps are one line, folded.
#[cfg(unix)]
#[gpui_kit::test]
fn a_draft_starting_sends_nothing_more_and_keeps_what_is_written_meanwhile(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let pids = dir.0.join("agent-pids");
    write_named_agents(&dir, &[("slow", "Slow", &slow_agent(&dir, &pids, "1"))], "slow");
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);

    send_draft(cx, window, "first");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            painted(window).contains("Starting the session"),
            "it says so: {}",
            painted(window)
        );
        assert!(painted(window).contains("first"), "the message is in the chat");
        // Written meanwhile, and Enter pressed: nothing more starts, nothing is lost.
        window.input("then more", cx);
        window.press("enter", cx);
    })
    .unwrap();
    assert_eq!(draft_text(cx, &workspace), "then more");
    let steps = start_steps(cx, window);
    assert_eq!(steps.len(), 1, "{steps:?}");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    let field = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let panel = shell.session_panel(key).unwrap().read(cx);
        panel.composer().read(cx).input().read(cx).value().to_string()
    });
    assert_eq!(field, "then more", "what was written after the message follows");
    assert_eq!(std::fs::read_to_string(&pids).unwrap().lines().count(), 1, "one start");
    let mut sent = Vec::new();
    for _ in 0..300 {
        sent = user_messages(cx, &workspace, key);
        if !sent.is_empty() {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(sent, ["first"]);
    wait_until(cx, window, |window, _| {
        !window.find_all_by_label("Session started").is_empty()
    });
    assert_eq!(start_steps(cx, window), Vec::<String>::new(), "folded");
    let header = gpui_kit::ElementId::from((
        gpui_kit::ElementId::from((gpui_kit::ElementId::from("session-steps"), "strip")),
        "header",
    ));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(header, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let steps = start_steps(cx, window);
    assert!(
        steps[0].starts_with("Started Slow, done, "),
        "kept with the session: {steps:?}"
    );
}

/// A first message whose session cannot start stays in the field as it was written, its mention
/// an item still: sent again (another agent chosen), the item goes with it.
#[gpui_kit::test]
fn a_mention_stays_an_item_when_the_session_does_not_start(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(3, Reason::ReviewRequested)];
    // The default agent fails before any session; "Plain" starts.
    write_agents(&dir, &["--fail-initialize"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    open_draft(cx, window, &workspace);

    send_draft(cx, window, "look at https://example.com/acme/widget/pull/3");
    wait_start_failed(cx, window);
    let steps = start_steps(cx, window);
    assert!(steps[0].starts_with("Read acme/widget#3, done, "), "{steps:?}");
    assert!(steps[1].starts_with("Couldn't start Fake, failed, "), "{steps:?}");
    let tokens = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = workspace.read(cx).shell().unwrap().read(cx);
            let draft = shell.active_draft().unwrap().read(cx);
            draft.composer().read(cx).input().read(cx).tokens().len()
        })
    };
    assert_eq!(tokens(cx), 1, "the mention is still an item");

    click(cx, window, "draft-agent");
    click_labelled(cx, window, "Plain");
    let input = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell
            .active_draft()
            .unwrap()
            .read(cx)
            .composer()
            .read(cx)
            .input()
            .clone()
    });
    cx.update_window(window, |_, window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&focus, cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    let mut sent = Vec::new();
    for _ in 0..300 {
        sent = user_messages(cx, &workspace, key);
        if !sent.is_empty() {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(sent, ["look at https://example.com/acme/widget/pull/3"]);
    let transcript = futures::executor::block_on(engine(cx, &workspace).session(key))
        .unwrap()
        .unwrap();
    let system_prompt = transcript.system_prompt.as_deref().unwrap_or_default();
    assert!(
        system_prompt.contains("This session is about acme/widget#3"),
        "the item went in the system prompt: {system_prompt}"
    );
}

/// A draft closed while its session starts: the start stops and leaves nothing (no session
/// listed, no folder, its agent stopped).
#[cfg(unix)]
#[gpui_kit::test]
fn a_draft_closed_while_its_session_starts_leaves_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let pids = dir.0.join("agent-pids");
    write_named_agents(&dir, &[("slow", "Slow", &slow_agent(&dir, &pids, "0.5"))], "slow");
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);

    send_draft(cx, window, "hello");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&pids).unwrap_or_default().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the agent never started");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());

    agents_ended(&pids);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
        let made = std::fs::read_dir(dir.0.join("sessions")).map_or(0, Iterator::count);
        if sessions.is_empty() && made == 0 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "a session or its folder stays");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new(), "nothing opened");
}

/// An item's tab closed while its session starts, as a draft: the start stops and leaves nothing
/// (no session listed, no folder, its agent stopped), whatever the agent was doing (#843).
#[cfg(unix)]
#[gpui_kit::test]
fn an_items_tab_closed_while_its_session_starts_leaves_nothing(cx: &mut TestAppContext) {
    let (dir, window, workspace) = open_items_with(&[1], |dir| {
        let pids = dir.0.join("agent-pids");
        write_named_agents(dir, &[("slow", "Slow", &slow_agent(dir, &pids, "0.5"))], "slow");
    })(cx);
    let pids = dir.0.join("agent-pids");
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    send_from_start(cx, window, "hello");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&pids).unwrap_or_default().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the agent never started");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());

    agents_ended(&pids);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
        let made = std::fs::read_dir(dir.0.join("sessions")).map_or(0, Iterator::count);
        if sessions.is_empty() && made == 0 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "a session or its folder stays");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new(), "nothing opened");
}

/// Review comments sent to an item whose session is starting are refused there, said why: one
/// first message. The session started, the refusal no longer shows, even once it is deleted
/// and the tab shows its start again.
#[cfg(unix)]
#[gpui_kit::test]
fn review_comments_while_an_items_session_starts_are_refused_and_the_refusal_goes_with_the_start(
    cx: &mut TestAppContext,
) {
    let (dir, window, workspace) = open_items_with(&[1], |dir| {
        let pids = dir.0.join("agent-pids");
        write_named_agents(
            dir,
            &[
                ("slow", "Slow", &slow_agent(dir, &pids, "1")),
                ("fake", "Fake", &fake_agent().display().to_string()),
            ],
            "slow",
        );
    })(cx);
    let _ = &dir;
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    send_from_start(cx, window, "hello");
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| {
            shell.send_to_agent(
                gargouille::pages::review::SendToAgent {
                    item: self::key(1),
                    comments: Vec::new(),
                    files: Vec::new(),
                },
                window,
                cx,
            );
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let problem = window.find(gpui_kit::ElementId::from("start-problem"));
        assert!(
            problem.label().is_some_and(|said| said.contains("is starting")),
            "{:?}",
            problem.label()
        );
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("its tab shows its session");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
        if sessions.len() == 1 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "one session: {}", sessions.len());
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }

    // Deleted, the tab shows its start again: no refusal from before.
    futures::executor::block_on(engine(cx, &workspace).delete_session(key)).unwrap();
    wait_until(cx, window, |window, _| window.try_find("start-composer").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(gpui_kit::ElementId::from("start-problem")).is_none());
    })
    .unwrap();
}

/// Stopped from its card while its session starts, a draft is where its message was written again:
/// the message in its field, before what was written meanwhile, its settings free, the card
/// saying it was stopped; and nothing is left: no session, no folder, no agent running (#895). The
/// keyboard is back in the field. Sent again, the next start takes the card's place.
#[cfg(unix)]
#[gpui_kit::test]
fn a_starting_session_stopped_leaves_nothing_and_gives_the_message_back(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let pids = dir.0.join("agent-pids");
    write_named_agents(&dir, &[("slow", "Slow", &slow_agent(&dir, &pids, "1"))], "slow");
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    open_draft(cx, window, &workspace);

    send_draft(cx, window, "hello");
    agent_runs(cx, &pids);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.input("and more", cx);
        let stop = window.find("start-stop");
        assert_eq!(stop.label(), Some("Stop starting"));
        window.click("start-stop", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let steps = start_steps(cx, window);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert!(steps[0].starts_with("Stopped starting Slow, stopped, "), "{steps:?}");
    nothing_left(cx, &workspace, &dir, &pids);
    assert_eq!(
        draft_text(cx, &workspace),
        "hello\nand more",
        "the message, then what was written meanwhile"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("draft-panel").is_some(), "still the draft");
        assert_eq!(window.find("draft-agent").disabled(), None, "its settings back");
        assert!(!window.find_all_by_label("Stopped by you").is_empty());
    })
    .unwrap();
    assert!(field_focused(cx, window, "draft-composer"), "not lost with Stop");

    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find_all_by_label("Stopped by you").is_empty(), "a next start");
        assert!(!window.find_all_by_label("Starting the session").is_empty());
    })
    .unwrap();
}

/// An item's start stopped while its session starts leaves nothing either, what was written back
/// in its field (#895).
#[cfg(unix)]
#[gpui_kit::test]
fn an_items_starting_session_stopped_leaves_nothing(cx: &mut TestAppContext) {
    let (dir, window, workspace) = open_items_with(&[1], |dir| {
        let pids = dir.0.join("agent-pids");
        write_named_agents(dir, &[("slow", "Slow", &slow_agent(dir, &pids, "1"))], "slow");
    })(cx);
    let pids = dir.0.join("agent-pids");
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    send_from_start(cx, window, "keep this");
    agent_runs(cx, &pids);
    click(cx, window, "start-stop");
    nothing_left(cx, &workspace, &dir, &pids);
    let written = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            field_value(window, "start-composer")
        })
        .unwrap();
    assert_eq!(written, "keep this", "what was written is back");
}

/// What is written in an item's tab while its session starts follows into the session's
/// composer, the keyboard with it.
#[cfg(unix)]
#[gpui_kit::test]
fn what_is_written_while_an_items_session_starts_follows(cx: &mut TestAppContext) {
    let (dir, window, workspace) = open_items_with(&[1], |dir| {
        let pids = dir.0.join("agent-pids");
        write_named_agents(dir, &[("slow", "Slow", &slow_agent(dir, &pids, "1"))], "slow");
    })(cx);
    let pids = dir.0.join("agent-pids");
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    send_from_start(cx, window, "hello");
    agent_runs(cx, &pids);
    cx.update_window(window, |_, window, cx| window.input("then this", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let written = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            field_value(window, "session-composer")
        })
        .unwrap();
    assert_eq!(written, "then this");
    assert!(field_focused(cx, window, "session-composer"));
}

/// A first turn the agent refuses comes after the start: the session is a real one, its tab
/// replaces the draft and says why, the message in its transcript.
#[gpui_kit::test]
fn a_refused_first_turn_leaves_the_session_saying_why(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    send_draft(cx, window, "fail");
    wait_until(cx, window, |window, _| {
        window.try_find("session-panel").is_some()
            && window
                .try_find(gpui_kit::ElementId::from(("session-problem", 0usize)))
                .is_some()
    });
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the session's tab replaced the draft");
    assert_eq!(tabs(cx, window).len(), 1);
    let mut sent = Vec::new();
    for _ in 0..300 {
        sent = user_messages(cx, &workspace, key);
        if !sent.is_empty() {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(sent, ["fail"], "the message is in its transcript");
}

/// `+` with an untouched draft open brings it forward rather than opening another; one with
/// something written opens a new one.
#[gpui_kit::test]
fn new_session_reuses_an_untouched_draft(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    let new_session = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            let shell = workspace.read(cx).shell().unwrap().clone();
            shell.update(cx, |shell, cx| shell.new_session(window, cx));
        })
        .unwrap();
    };
    new_session(cx);
    assert_eq!(tabs(cx, window), [("New session".to_owned(), true)], "the same draft");
    assert!(field_focused(cx, window, "draft-composer"));
    cx.update_window(window, |_, window, cx| window.input("half a thought", cx))
        .unwrap();
    new_session(cx);
    assert_eq!(
        tabs(cx, window),
        [("New session".to_owned(), false), ("New session".to_owned(), true)],
        "one written in stays, a new one opens"
    );
}

#[gpui_kit::test]
fn the_agent_chosen_starts_even_when_two_share_a_name(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let command = fake_agent().display().to_string();
    // The second one is chosen: the default.
    write_named_agents(
        &dir,
        &[("first", "Fake", &command), ("second", "Fake", &command)],
        "second",
    );
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    open_draft(cx, window, &workspace);
    send_draft(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session());
    let agent = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| Some(summary.key) == key)
        .map(|summary| summary.agent);
    assert_eq!(agent.as_deref(), Some("second"));
}
