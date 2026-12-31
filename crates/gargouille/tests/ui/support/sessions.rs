//! Sessions on the fake agent: started, written to, answered.

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

use gargouille::Workspace;
use gargouille::state::SessionModel;
use gargouille_model::agent::SessionKey;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use super::{TempDir, chosen_in_inbox, click, click_with, engine, field_focused, row_id, secondary_key, wait_until};

/// The fake agent `gargouille-agent` builds, next to this test binary's target directory: a
/// workspace test run builds it.
pub fn fake_agent() -> PathBuf {
    let name = format!("fake-agent{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no {name} above {}: run the tests of the whole workspace",
                exe.display()
            )
        })
}

/// Writes `agents.toml` in `dir`: the fake agent as `fake` (the default) with `args`, and as
/// `plain`, without them.
pub fn write_agents(dir: &TempDir, args: &[&str]) {
    let mut file = gargouille_engine::AgentsFile::open(&dir.0.join("agents.toml")).unwrap();
    for (id, name, args) in [("fake", "Fake", args), ("plain", "Plain", &[][..])] {
        file.set_agent(&gargouille_engine::NewAgent {
            id: id.into(),
            name: name.into(),
            command: fake_agent().display().to_string(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Vec::new(),
        })
        .unwrap();
    }
    file.set_default(Some("fake")).unwrap();
    file.save().unwrap();
}

/// Starts a session with the default agent in `folder`, through the engine (how the app starts
/// one is tested on its own: a draft and its first message), and opens it in its tab from the
/// Agents place. Its key.
pub fn start_in_folder(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    folder: &std::path::Path,
) -> SessionKey {
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    let mut agent = None;
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        agent = shell
            .sessions()
            .read(cx)
            .list()
            .read(cx)
            .agent_for(None)
            .map(|agent| agent.id.clone());
        agent.is_some()
    });
    let key = futures::executor::block_on(engine(cx, workspace).start_session(
        agent.unwrap(),
        folder.to_path_buf(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(key, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    key
}

/// The open tab's session model.
pub fn session_model(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
) -> gpui_kit::Entity<SessionModel> {
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell
            .session_panel(key)
            .expect("its tab is open")
            .read(cx)
            .model()
            .clone()
    })
}

/// Writes `prompt` in the open session's composer and sends it with Enter.
pub fn send(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
    prompt: &str,
) {
    let input = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let panel = shell.session_panel(key).expect("its tab is open").read(cx);
        panel.composer().read(cx).input().clone()
    });
    cx.update_window(window, |_, window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&focus, cx);
        window.input(prompt, cx);
        window.press("enter", cx);
    })
    .unwrap();
}

/// The label of the session's state, in its tab.
pub fn state_label(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find("session-state").label().unwrap_or_default().to_owned()
    })
    .unwrap()
}

/// The entry of `model` that `is` holds, with its seq.
pub fn find_entry<T>(
    cx: &mut TestAppContext,
    model: &gpui_kit::Entity<SessionModel>,
    is: impl Fn(&gargouille_model::agent::Entry) -> Option<T>,
) -> Option<(i64, T)> {
    cx.update(|cx| {
        model
            .read(cx)
            .entries()
            .iter()
            .find_map(|entry| is(&entry.entry).map(|found| (entry.seq, found)))
    })
}

/// The permission request `model` holds: its entry's seq and its id.
pub fn permission_request(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    model: &gpui_kit::Entity<SessionModel>,
) -> (i64, gargouille_model::agent::RequestId) {
    wait_until(cx, window, |_, cx| {
        model
            .read(cx)
            .entries()
            .iter()
            .any(|entry| matches!(entry.entry, gargouille_model::agent::Entry::Permission { .. }))
    });
    find_entry(cx, model, |entry| match entry {
        gargouille_model::agent::Entry::Permission { request, .. } => Some(request.id),
        _ => None,
    })
    .unwrap()
}

/// The question `model` holds: its entry's seq and its id.
pub fn question_request(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    model: &gpui_kit::Entity<SessionModel>,
) -> (i64, gargouille_model::agent::RequestId) {
    wait_until(cx, window, |_, cx| {
        model
            .read(cx)
            .entries()
            .iter()
            .any(|entry| matches!(entry.entry, gargouille_model::agent::Entry::Question { .. }))
    });
    find_entry(cx, model, |entry| match entry {
        gargouille_model::agent::Entry::Question { question, .. } => Some(question.id),
        _ => None,
    })
    .unwrap()
}

/// Writes `agents.toml` in `dir` with `agents`: (id, name, command), `default` the default.
pub fn write_named_agents(dir: &TempDir, agents: &[(&str, &str, &str)], default: &str) {
    let mut file = gargouille_engine::AgentsFile::open(&dir.0.join("agents.toml")).unwrap();
    for (id, name, command) in agents {
        file.set_agent(&gargouille_engine::NewAgent {
            id: (*id).into(),
            name: (*name).into(),
            command: (*command).into(),
            args: Vec::new(),
            env: Vec::new(),
        })
        .unwrap();
    }
    file.set_default(Some(default)).unwrap();
    file.save().unwrap();
}

/// Opens a draft session from the Agents place's `+`, once the agents are read: at once, no form
/// asking anything (#696).
pub fn open_draft(cx: &mut TestAppContext, window: AnyWindowHandle, workspace: &gpui_kit::Entity<Workspace>) {
    cx.update_window(window, |_, window, cx| window.click("place-agents", cx))
        .unwrap();
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("new-session").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        window.hover("agents-panel", cx);
        window.render_frame(cx);
        window.click("new-session", cx);
        window.render_frame(cx);
        assert!(window.try_find("draft-panel").is_some(), "the draft opens at once");
        assert!(
            window
                .try_find(gpui_kit::ElementId::from(("dialog-action", 0usize)))
                .is_none(),
            "no form asks where"
        );
    })
    .unwrap();
    assert!(field_focused(cx, window, "draft-composer"), "its field takes the focus");
}

/// What the active draft's composer holds.
pub fn draft_text(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>) -> String {
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let draft = shell.active_draft().expect("a draft is the active tab").read(cx);
        draft.composer().read(cx).input().read(cx).value().to_string()
    })
}

/// Writes `message` in the active draft's composer, which has the focus, and sends it.
pub fn send_draft(cx: &mut TestAppContext, window: AnyWindowHandle, message: &str) {
    assert!(
        field_focused(cx, window, "draft-composer"),
        "the draft's field has the focus"
    );
    cx.update_window(window, |_, window, cx| {
        window.input(message, cx);
        window.press("enter", cx);
    })
    .unwrap();
}

/// Waits until a session's start says it failed, on its card.
pub fn wait_start_failed(cx: &mut TestAppContext, window: AnyWindowHandle) {
    wait_until(cx, window, |window, _| {
        !window.find_all_by_label("The session didn't start").is_empty()
    });
}

/// An agent that says it runs (its pid, in `pids`), then takes `seconds` to start: the fake agent
/// after a sleep. Its command.
#[cfg(unix)]
pub fn slow_agent(dir: &TempDir, pids: &Path, seconds: &str) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let script = dir.0.join("slow-agent");
    let sleep = gargouille_platform::find_program("sleep").expect("sleep");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ >> '{}'\n'{}' {seconds}\nexec '{}' \"$@\"\n",
            pids.display(),
            sleep.display(),
            fake_agent().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

/// Writes `text` in session `key`'s composer, without sending it.
pub fn write_in_composer(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
    text: &str,
) {
    let input = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let panel = shell.session_panel(key).expect("its tab is open").read(cx);
        panel.composer().read(cx).input().clone()
    });
    cx.update_window(window, |_, window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(input.read(cx), cx);
        window.focus(&focus, cx);
        window.input(text, cx);
    })
    .unwrap();
}

/// The sub-agents of `parent` the engine stores, once `count` are.
pub fn subagents_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    parent: SessionKey,
    count: usize,
) -> Vec<gargouille_model::agent::SessionSummary> {
    let engine = engine(cx, workspace);
    let mut children = Vec::new();
    wait_until(cx, window, |_, _| {
        children = futures::executor::block_on(engine.subagents(parent)).unwrap();
        children.len() >= count
    });
    children
}

/// Waits for the session the first message started: its conversation shows.
pub fn session_starts(cx: &mut TestAppContext, window: AnyWindowHandle) {
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
}

/// Every prompt the fake agent received (`--prompts-to file`), one line of ACP JSON each.
pub fn prompts_received(file: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Chooses the inbox's rows `numbers` (the first clicked, the others toggled) and starts a
/// session with them from the bar: its draft opens at once, no form asking anything, and the
/// selection ends (#603, #696).
pub fn draft_with_chosen(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    numbers: &[u64],
) {
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    let toggle = secondary_key(cx);
    click(cx, window, row_id(numbers[0]));
    for &n in &numbers[1..] {
        click_with(cx, window, row_id(n), toggle);
    }
    assert_eq!(chosen_in_inbox(cx, workspace), numbers);
    click(cx, window, "inbox-selection-start");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("draft-panel").is_some(), "its draft opens at once");
        assert!(
            window
                .try_find(gpui_kit::ElementId::from(("dialog-action", 0usize)))
                .is_none(),
            "no form"
        );
    })
    .unwrap();
    assert_eq!(chosen_in_inbox(cx, workspace), Vec::<u64>::new(), "the selection ends");
    assert!(field_focused(cx, window, "draft-composer"), "its field takes the focus");
}

/// The user messages of session `key`'s transcript, as stored.
pub fn user_messages(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>, key: SessionKey) -> Vec<String> {
    let model = session_model(cx, workspace, key);
    cx.update(|cx| {
        model
            .read(cx)
            .entries()
            .iter()
            .filter_map(|entry| match &entry.entry {
                gargouille_model::agent::Entry::Message {
                    role: gargouille_model::agent::MessageRole::User,
                    text,
                    ..
                } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}
