//! Settings › Agents, on the fake agent.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gargouille::Vault;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window, point};

use super::{open_agents, open_providers, open_settings, provider_row, replace_in, write_settings_agents};
use crate::support::{
    FAKE_KEY, Fake, SOURCES, TempDir, child_of, click, close_settings, dialog_action, engine, engine_of, fake_agent,
    focused, labels, menu_items, press, said, said_label, settings_row, settings_title, setup, tab_to, type_in,
    value_in, wait_until,
};

/// The row of agent `id` in the Agents tab.
fn agent_row(id: &str) -> String {
    format!("agent-{id}")
}

/// What the description of agent `id`'s row says.
fn agent_about(window: &Window, id: &str) -> String {
    said(window, child_of(&agent_row(id), "description")).unwrap_or_default()
}

#[gpui_kit::test]
fn the_agents_tab_lists_the_agents_with_what_each_said(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);
    assert_eq!(settings_title(cx, window).as_deref(), Some("Agents"));
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(settings_row("agents")).selected(), Some(true));
        assert_eq!(window.find(agent_row("fake")).label(), Some("Fake"));
        let about = agent_about(window, "fake");
        assert_eq!(
            about, "Its own sign-in: Fake login, Fake terminal login",
            "how it reaches its model; ACP 2 goes without saying"
        );
        assert_eq!(said(window, "agent-note-fake").as_deref(), Some("Default"));

        assert_eq!(agent_about(window, "old"), "Sign-in managed by Old · ACP 1, deprecated");
        assert!(window.try_find("agent-note-old").is_none(), "not the default");

        let problem = said(window, "agent-problem-broken").unwrap_or_default();
        assert!(problem.contains("it broke"), "{problem}");

        assert_eq!(agent_about(window, "missing"), "gargouille-no-such-agent not found");
        assert_eq!(said(window, "agent-note-missing").as_deref(), Some("Not installed"));
        assert_eq!(
            window.find(agent_row("claude")).label(),
            Some("Claude"),
            "Gargouille's own agents too"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agents_row_opens_its_tab_with_what_it_supports(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);
    click(cx, window, agent_row("fake"));
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    assert_eq!(settings_title(cx, window).as_deref(), Some("Fake"));
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(settings_row("agent/fake")).selected(), Some(true));
        assert_eq!(said(window, "agent-protocol").as_deref(), Some("ACP 2"));
        assert!(window.try_find("agent-deprecated").is_none());
        let program = said(window, "agent-program").unwrap_or_default();
        assert!(program.starts_with("fake-agent "), "{program}");
        assert!(
            window.try_find("agent-start-command").is_some(),
            "how it starts: its command, arguments and variables"
        );
        assert_eq!(said(window, "agent-prompts").as_deref(), Some("Text, images"));
        assert_eq!(said(window, "agent-sessions").as_deref(), Some("Resume, list, close"));
        assert_eq!(window.find("agent-own-sign-in").label(), Some("Its own sign-in"));
        assert_eq!(
            said(window, child_of("agent-own-sign-in", "description")).as_deref(),
            Some("Fake signs in with Fake login or Fake terminal login."),
            "its methods named, no command line, no environment"
        );
        assert_eq!(
            said(window, "agent-no-provider").as_deref(),
            Some("Fake cannot use a provider of Gargouille's.")
        );
        assert!(window.try_find("agent-make-default").is_none(), "it is the default");
        assert!(window.try_find("agent-check").is_some());
    })
    .unwrap();

    // Its chevron opens an ACP 1 agent's tab, said deprecated; the row stays closed.
    click(cx, window, settings_row("agents"));
    click(cx, window, "agent-open-old");
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    assert_eq!(settings_title(cx, window).as_deref(), Some("Old"));
    cx.update_window(window, |_, window, _| {
        assert_eq!(said(window, "agent-protocol").as_deref(), Some("ACP 1"));
        assert!(window.try_find("agent-deprecated").is_some());
        assert_eq!(
            window.find("agent-own-sign-in").label(),
            Some("Its own sign-in"),
            "no methods advertised: the agent manages it"
        );
    })
    .unwrap();

    // An agent that fails to start says why in its tab.
    click(cx, window, settings_row("agents"));
    click(cx, window, agent_row("broken"));
    wait_until(cx, window, |window, _| said(window, "agent-problem").is_some());
    cx.update_window(window, |_, window, _| {
        let problem = said(window, "agent-problem").unwrap_or_default();
        assert!(problem.contains("it broke"), "{problem}");
        assert!(window.try_find("agent-protocol").is_none(), "nothing it did not say");
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agent_is_made_the_default_in_agents_toml(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let (window, workspace) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);
    click(cx, window, agent_row("old"));
    wait_until(cx, window, |window, _| window.try_find("agent-make-default").is_some());
    let before = engine_of(cx, &workspace);
    click(cx, window, "agent-make-default");
    wait_until(cx, window, |window, _| window.try_find("agent-make-default").is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("default = \"old\""), "{written}");
    cx.run_until_parked();
    assert_eq!(
        engine_of(cx, &workspace),
        before,
        "the running engine takes it: running sessions keep going"
    );
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| {
        said(window, "agent-note-old").as_deref() == Some("Default")
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("agent-note-fake").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agent_is_added_in_a_dialog_and_removed_from_its_tab(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let (window, workspace) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);

    click(cx, window, "add-agent");
    wait_until(cx, window, |window, _| window.try_find("add-agent-name").is_some());
    assert!(
        focused(cx, window, &"add-agent-name".into()),
        "the first field has the focus"
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("add-agent-name").is_none());

    click(cx, window, "add-agent");
    wait_until(cx, window, |window, _| window.try_find("add-agent-name").is_some());
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        said(window, child_of("add-agent-name-field", "error")).is_some()
            && said(window, child_of("add-agent-command-field", "error")).is_some()
    });
    let before = engine_of(cx, &workspace);
    type_in(cx, window, "add-agent-name", "Mine");
    type_in(cx, window, "add-agent-command", &fake_agent().display().to_string());
    type_in(cx, window, "add-agent-args", "--protocol 2");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("add-agent-name").is_none() && agent_about(window, "mine") == "Sign-in managed by Mine"
    });
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("id = \"mine\""), "{written}");
    assert!(written.contains("args = [\"--protocol\", \"2\"]"), "{written}");
    assert_eq!(engine_of(cx, &workspace), before, "the running engine takes it");

    click(cx, window, agent_row("mine"));
    wait_until(cx, window, |window, _| window.try_find("agent-remove").is_some());
    click(cx, window, "agent-remove");
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    assert!(
        std::fs::read_to_string(&path).unwrap().contains("\"mine\""),
        "not before confirming"
    );
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| {
        window.try_find(agent_row("mine")).is_none() && window.try_find("agent-remove").is_none()
    });
    assert_eq!(
        settings_title(cx, window).as_deref(),
        Some("Agents"),
        "its section stands for it"
    );
    assert!(!std::fs::read_to_string(&path).unwrap().contains("\"mine\""));

    // The user's agents can be removed from their tab, the default too; Gargouille's own cannot.
    click(cx, window, agent_row("fake"));
    wait_until(cx, window, |window, _| window.try_find("agent-check").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("agent-remove").is_some(),
            "the user's, even the default"
        );
    })
    .unwrap();
    click(cx, window, settings_row("agents"));
    click(cx, window, agent_row("claude"));
    // Not installed here: its page says how it starts, and offers Make default only.
    wait_until(cx, window, |window, _| window.try_find("agent-make-default").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("agent-remove").is_none(), "comes with Gargouille");
    })
    .unwrap();
}

/// Opens the tab of agent `id` from the Agents.
fn open_agent(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| window.try_find("agents-page").is_some());
    click(cx, window, agent_row(id));
    wait_until(cx, window, |window, _| window.try_find("agent-start-applies").is_some());
}

/// The value at the end of row `id`.
fn row_value(window: &Window, id: &str) -> Option<String> {
    said_label(window, child_of(id, "value-label"))
}

/// The row of agent variable `name`.
fn variable(name: &str) -> String {
    format!("agent-variable-{name}")
}

#[gpui_kit::test]
fn an_agents_page_says_how_it_starts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agent(cx, window, "fake");
    let path = fake_agent().display().to_string();
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "agent-start-applies").as_deref(),
            Some("Kept in agents.toml. A change applies to the agent's next session.")
        );
        assert_eq!(row_value(window, "agent-start-command").as_deref(), Some(path.as_str()));
        assert_eq!(
            said(window, "agent-start-command-found"),
            Some(format!("Found at {path}")),
            "where it was found"
        );
        assert!(
            row_value(window, "agent-start-arguments")
                .unwrap_or_default()
                .starts_with("--protocol 2 --sign-in"),
            "its arguments, in order"
        );
        assert!(window.try_find("agent-start-variables-none").is_some());
        assert!(
            window.try_find("agent-start-command-reset").is_none(),
            "the user's own: nothing to reset to"
        );
    })
    .unwrap();

    // A built-in agent whose command is not found: what to do, and its built-in variable with
    // what it does.
    open_agent(cx, window, "claude");
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "agent-start-command-missing").as_deref(),
            Some("Not found in your login shell's PATH")
        );
        assert_eq!(
            said(window, "agent-start-install").as_deref(),
            Some("npm install -g @agentclientprotocol/claude-agent-acp")
        );
        assert!(window.try_find("agent-start-command-choose").is_some());
        assert!(window.try_find("agent-start-command-check").is_some());
        assert!(
            window.try_find("agent-problem").is_none() && window.try_find("agent-check").is_none(),
            "said once, in the command's row"
        );
        assert_eq!(said(window, "agent-start-arguments-none").as_deref(), Some("None"));
        let todo = variable("CLAUDE_CODE_ENABLE_TODO_TOOLS");
        assert_eq!(row_value(window, &todo).as_deref(), Some("1"));
        assert_eq!(
            said_label(window, format!("{todo}-note")).as_deref(),
            Some("Turns on Claude Code's todo tools, shown as the session's plan")
        );
        assert_eq!(
            said_label(window, format!("{todo}-origin")).as_deref(),
            Some("Built in")
        );
        assert!(window.try_find(format!("{todo}-reset")).is_none(), "as it comes");
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agents_page_scrolls_in_a_short_window(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agent(cx, window, "fake");
    wait_until(cx, window, |window, _| window.try_find("agent-check").is_some());
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(480.0)));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let page = window.find("agent-page").bounds();
        let applies = window.find("agent-start-applies").bounds();
        let program = window.find("agent-start-program-surface").bounds();
        let add = window.find("agent-start-add-variable").bounds();
        let check = window.find("agent-check").bounds();
        assert!(
            applies.bottom() <= program.top() && program.bottom() <= add.top() && add.bottom() <= check.top(),
            "one under the other: {applies:?}, {program:?}, {add:?}, {check:?}"
        );
        assert!(check.top() >= page.bottom(), "taller than the window: {check:?}");

        window.scroll(
            "agent-page",
            gpui_kit::ScrollDelta::Pixels(point(Pixels::from(0.0), Pixels::from(-5000.0))),
            cx,
        );
        window.render_frame(cx);
        let check = window.find("agent-check").bounds();
        assert!(
            check.top() >= page.top() && check.bottom() <= page.bottom(),
            "the last button, reached by scrolling: {check:?} in {page:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn in_a_narrow_page_the_commands_value_is_beside_where_it_was_found(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agent(cx, window, "fake");
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(848.0), Pixels::from(900.0)));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let found = window.find("agent-start-command-found").bounds();
        let value = window.find(child_of("agent-start-command", "value")).bounds();
        assert!(found.right() <= value.left(), "{found:?} runs under {value:?}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_built_in_variable_is_changed_and_reset_without_stopping_the_engine(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let before_file = std::fs::read_to_string(&path).unwrap();
    let (window, workspace) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agent(cx, window, "claude");
    let engine = engine_of(cx, &workspace);
    let todo = variable("CLAUDE_CODE_ENABLE_TODO_TOOLS");

    let items = menu_items(cx, window, &format!("{todo}-more"));
    assert_eq!(labels(&items), ["Edit…"], "a built-in variable is never removed");
    click(cx, window, items[0].1.clone());
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-value").is_some()
    });
    replace_in(cx, window, "agent-variable-value", "0");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-value").is_none() && row_value(window, &todo).as_deref() == Some("0")
    });
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("id = \"claude\"\nenv = { CLAUDE_CODE_ENABLE_TODO_TOOLS = \"0\" }"),
        "only what changed: {written}"
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said_label(window, format!("{todo}-origin")).as_deref(),
            Some("Changed from the built-in")
        );
    })
    .unwrap();
    assert_eq!(
        engine_of(cx, &workspace),
        engine,
        "the engine keeps running: sessions keep going"
    );

    click(cx, window, format!("{todo}-reset"));
    wait_until(cx, window, |window, _| row_value(window, &todo).as_deref() == Some("1"));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        before_file,
        "reset to the built-in"
    );
}

#[gpui_kit::test]
fn a_secret_variable_is_kept_in_the_keychain_and_shown_only_when_asked(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let setup = setup(&dir, &fake, SOURCES);
    let vault = Arc::clone(&setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_agent(cx, window, "fake");

    click(cx, window, "agent-start-add-variable");
    wait_until(cx, window, |window, _| window.try_find("agent-variable-name").is_some());
    type_in(cx, window, "agent-variable-name", "2FA");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        said(window, child_of("agent-variable-name-field", "error")).is_some()
    });
    replace_in(cx, window, "agent-variable-name", "MINE_API_KEY");
    cx.update_window(window, |_, window, _| {
        assert!(
            said(window, child_of("agent-variable-name-field", "description"))
                .unwrap_or_default()
                .contains("check Secret"),
            "a hint, never ticked for the user"
        );
        assert_eq!(window.find("agent-variable-secret").checked(), Some(false));
    })
    .unwrap();
    click(cx, window, "agent-variable-secret");
    type_in(cx, window, "agent-variable-value", "s3cret-value");
    click(cx, window, dialog_action(1));
    let row = variable("MINE_API_KEY");
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-name").is_none() && window.try_find(row.clone()).is_some()
    });
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("MINE_API_KEY = { keychain = \"agent/fake/MINE_API_KEY\" }"),
        "a reference only: {written}"
    );
    assert!(!written.contains("s3cret-value"), "the value is not in agents.toml");
    let kept = futures::executor::block_on(vault.get("agent/fake/MINE_API_KEY")).unwrap();
    assert!(kept.as_deref() == Some("s3cret-value"), "the value is in the keychain");
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said_label(window, format!("{row}-origin")).as_deref(),
            Some("Added by you, kept in the system keychain")
        );
        assert!(
            said_label(window, row.clone()).is_none_or(|said| !said.contains("s3cret-value")),
            "hidden"
        );
    })
    .unwrap();

    let secret = "agent-variable-secret-MINE_API_KEY";
    click(cx, window, child_of(secret, "toggle"));
    wait_until(cx, window, |window, _| {
        said_label(window, child_of(secret, "value")).as_deref() == Some("s3cret-value")
    });
    click(cx, window, child_of(secret, "toggle"));
    wait_until(cx, window, |window, _| {
        said_label(window, child_of(secret, "value")).as_deref() != Some("s3cret-value")
    });

    // Removed: from agents.toml and the keychain.
    let items = menu_items(cx, window, &format!("{row}-more"));
    assert_eq!(labels(&items), ["Edit…", "Remove"]);
    click(cx, window, items[1].1.clone());
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_none());
    assert!(!std::fs::read_to_string(&path).unwrap().contains("MINE_API_KEY"));
    // Forgotten once agents.toml no longer names it, on the keychain's own thread.
    wait_until(cx, window, |_, _| {
        futures::executor::block_on(vault.get("agent/fake/MINE_API_KEY"))
            .unwrap()
            .is_none()
    });
}

/// Opens the Edit dialog of agent variable `name`.
fn edit_variable(cx: &mut TestAppContext, window: AnyWindowHandle, name: &str) {
    let items = menu_items(cx, window, &format!("{}-more", variable(name)));
    click(cx, window, items[0].1.clone());
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-value").is_some()
    });
}

/// What the keychain keeps under `account`.
fn kept(vault: &Arc<dyn Vault>, account: &str) -> Option<String> {
    futures::executor::block_on(vault.get(account)).unwrap()
}

#[gpui_kit::test]
fn a_kept_secret_is_written_never_read_back_and_made_public_on_request(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let mut file = gargouille_engine::AgentsFile::open(&path).unwrap();
    let account = gargouille_engine::secret_account("fake", "MINE_API_KEY");
    file.set_variable(
        "fake",
        "MINE_API_KEY",
        &gargouille_engine::EnvValue::Keychain(account.clone()),
    )
    .unwrap();
    file.save().unwrap();
    let setup = setup(&dir, &fake, SOURCES);
    let vault = Arc::clone(&setup.vault);
    futures::executor::block_on(vault.set(account.clone(), "old-value".into())).unwrap();
    let (window, _) = open_settings(cx, setup);
    open_agent(cx, window, "fake");
    let secret = "agent-variable-secret-MINE_API_KEY";
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, _| said_label(window, child_of(secret, "value")))
            .unwrap()
    };
    click(cx, window, child_of(secret, "toggle"));
    wait_until(cx, window, |window, _| {
        said_label(window, child_of(secret, "value")).as_deref() == Some("old-value")
    });

    // Edit opens it empty; saved empty, the keychain keeps it.
    edit_variable(cx, window, "MINE_API_KEY");
    cx.update_window(window, |_, window, _| {
        assert!(value_in(window, "agent-variable-value").is_empty(), "never read back");
        assert_eq!(window.find("agent-variable-secret").checked(), Some(true));
    })
    .unwrap();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-value").is_none()
    });
    assert!(kept(&vault, &account).as_deref() == Some("old-value"), "kept as it was");

    // Replaced: the old value shown goes.
    edit_variable(cx, window, "MINE_API_KEY");
    type_in(cx, window, "agent-variable-value", "new-value");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-value").is_none()
    });
    assert!(
        kept(&vault, &account).as_deref() == Some("new-value"),
        "replaced in the keychain"
    );
    assert!(
        shown(cx).as_deref() != Some("old-value"),
        "the old value is no longer shown"
    );
    assert!(!std::fs::read_to_string(&path).unwrap().contains("new-value"));

    // Made public: written in clear, gone from the keychain.
    edit_variable(cx, window, "MINE_API_KEY");
    click(cx, window, "agent-variable-secret");
    type_in(cx, window, "agent-variable-value", "public-value");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("agent-variable-value").is_none()
    });
    cx.run_until_parked();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("MINE_API_KEY = \"public-value\""),
        "in agents.toml, in clear"
    );
    // Forgotten once agents.toml no longer names it, on the keychain's own thread.
    wait_until(cx, window, |_, _| kept(&vault, &account).is_none());
}

#[gpui_kit::test]
fn a_running_session_on_old_settings_is_counted_until_it_ends(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, workspace) = open_settings(cx, setup(&dir, &fake, SOURCES));
    let engine = engine(cx, &workspace);
    let session = futures::executor::block_on(engine.start_session(
        "old".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
    .unwrap();
    open_agent(cx, window, "old");
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("agent-start-outdated").is_none(), "as it started");
    })
    .unwrap();

    click(cx, window, "agent-start-add-variable");
    wait_until(cx, window, |window, _| window.try_find("agent-variable-name").is_some());
    type_in(cx, window, "agent-variable-name", "FAKE_MODE");
    type_in(cx, window, "agent-variable-value", "new");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        said(window, "agent-start-outdated").as_deref()
            == Some("One running session uses the old settings until it is started again.")
    });

    futures::executor::block_on(engine.close_session(session)).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("agent-start-outdated").is_none()
    });
}

#[gpui_kit::test]
fn the_command_and_arguments_are_edited_in_place_and_reset(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agent(cx, window, "opencode");

    click(cx, window, "agent-start-arguments-edit");
    wait_until(cx, window, |window, _| {
        window.try_find("agent-start-argument-list").is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("agent-start-command-edit").is_none(),
            "one row at a time"
        );
    })
    .unwrap();
    click(cx, window, "agent-start-argument-list-add");
    cx.update_window(window, |_, window, cx| {
        window.input("--print-logs", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.press("alt-up", cx))
        .unwrap();
    cx.run_until_parked();
    click(cx, window, "agent-start-arguments-save");
    wait_until(cx, window, |window, _| {
        row_value(window, "agent-start-arguments").as_deref() == Some("--print-logs acp")
    });
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("id = \"opencode\"\nargs = [\"--print-logs\", \"acp\"]"),
        "{written}"
    );
    click(cx, window, "agent-start-arguments-reset");
    wait_until(cx, window, |window, _| {
        row_value(window, "agent-start-arguments").as_deref() == Some("acp")
    });

    click(cx, window, "agent-start-command-edit");
    wait_until(cx, window, |window, _| {
        window.try_find("agent-start-command-input").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("agent-start-command-input", cx);
        window.press("secondary-a", cx);
        window.press("backspace", cx);
    })
    .unwrap();
    cx.run_until_parked();
    click(cx, window, "agent-start-command-save");
    wait_until(cx, window, |window, _| {
        said(window, child_of("agent-start-command-field", "error")).is_some()
    });
    replace_in(cx, window, "agent-start-command-input", "/opt/opencode/bin/opencode");
    click(cx, window, "agent-start-command-save");
    wait_until(cx, window, |window, _| {
        row_value(window, "agent-start-command").as_deref() == Some("/opt/opencode/bin/opencode")
    });
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("id = \"opencode\"\ncommand = \"/opt/opencode/bin/opencode\"")
    );
    click(cx, window, "agent-start-command-reset");
    wait_until(cx, window, |window, _| {
        row_value(window, "agent-start-command").as_deref() == Some("opencode")
    });
    assert!(!std::fs::read_to_string(&path).unwrap().contains("opencode"));
}

/// Escape in a row edited in place ends that, not the settings.
#[gpui_kit::test]
fn escape_leaves_the_row_edited_as_it_was_and_the_settings_open(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agent(cx, window, "opencode");
    // From the field, and from a button of the row.
    for (row, edit, value, elsewhere) in [
        ("agent-start-command", "agent-start-command-edit", "opencode", false),
        ("agent-start-command", "agent-start-command-edit", "opencode", true),
        ("agent-start-arguments", "agent-start-arguments-edit", "acp", false),
    ] {
        click(cx, window, edit);
        cx.simulate_input(window, "typed");
        if elsewhere {
            tab_to(cx, window, &"agent-start-command-save".into());
        }
        press(cx, window, "escape");
        cx.run_until_parked();
        assert_eq!(settings_title(cx, window).as_deref(), Some("OpenCode"), "still open");
        cx.update_window(window, |_, window, _| {
            assert_eq!(row_value(window, row).as_deref(), Some(value), "as it was");
        })
        .unwrap();
        assert!(focused(cx, window, &edit.into()), "{edit}: the focus is back on it");
    }
    close_settings(cx, window);
}

#[gpui_kit::test]
fn an_agent_that_could_not_be_removed_keeps_what_it_said(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);
    click(cx, window, agent_row("old"));
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    // agents.toml can no longer be changed: removing fails.
    std::fs::write(&path, "version = 1\n[[agent]]\nid = \"broken\"\n").unwrap();
    click(cx, window, "agent-remove");
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| window.try_find("ok").is_none());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "agent-protocol").as_deref(),
            Some("ACP 1"),
            "its tab still shows what it said"
        );
    })
    .unwrap();
    click(cx, window, settings_row("agents"));
    cx.update_window(window, |_, window, _| {
        let about = agent_about(window, "old");
        assert!(about.starts_with("Sign-in managed by Old"), "{about}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn removing_the_default_agent_leaves_no_default(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let path = write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);
    click(cx, window, agent_row("fake"));
    wait_until(cx, window, |window, _| window.try_find("agent-remove").is_some());
    click(cx, window, "agent-remove");
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| window.try_find(agent_row("fake")).is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        !written.contains("\"fake\"") && !written.contains("default"),
        "{written}"
    );
}

/// A `providers.toml` with the fake gateway (its key in the vault) and a local provider without
/// a key, both recorded as speaking OpenAI's form only.
/// Claude's provider as claude-agent-acp lists it: Anthropic's form, and clouds'.
const CLAUDE_PROVIDERS: &str = r#"[{"providerId":"main","supported":["anthropic","bedrock","vertex"],"required":true,"current":{"apiType":"anthropic","baseUrl":"https://api.anthropic.com"}}]"#;

/// Writes, for the agents' model access: `providers.toml` with `acme` (Anthropic's form, its key
/// in `vault`), and `agents.toml` with `routed` (ACP 2, taking Anthropic's form, not signed in,
/// through `acme` when `through` says so) and `old` (ACP 1: it takes no provider).
fn write_routed_agents(dir: &TempDir, vault: &Arc<dyn Vault>, through: bool) -> PathBuf {
    std::fs::write(
        dir.0.join("providers.toml"),
        "version = 1\n\n[[provider]]\nid = \"acme\"\nname = \"Acme gateway\"\nurl = \"https://llm.example.com\"\nforms = [\"anthropic\"]\n",
    )
    .unwrap();
    futures::executor::block_on(vault.set("provider/acme".into(), FAKE_KEY.into())).unwrap();
    let path = dir.0.join("agents.toml");
    let signed_in = dir.0.join("signed-in").display().to_string();
    let fake = fake_agent().display().to_string();
    let mut file = gargouille_engine::AgentsFile::open(&path).unwrap();
    for (id, name, args) in [
        (
            "routed",
            "Routed",
            vec![
                "--protocol",
                "2",
                "--sign-in",
                signed_in.as_str(),
                "--providers",
                CLAUDE_PROVIDERS,
                "--auth-status",
                r#"{"state":"unauthenticated"}"#,
            ],
        ),
        ("old", "Old", Vec::new()),
    ] {
        file.set_agent(&gargouille_engine::NewAgent {
            id: id.into(),
            name: name.into(),
            command: fake.clone(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Vec::new(),
        })
        .unwrap();
    }
    if through {
        file.set_provider("routed", Some("acme")).unwrap();
    }
    file.save().unwrap();
    path
}

/// The provider agent `id` reaches its model through, as `agents.toml` says.
fn provider_of(path: &Path, id: &str) -> Option<String> {
    gargouille_engine::AgentsConfig::load(path)
        .unwrap()
        .agent(id)
        .and_then(|agent| agent.provider.clone())
}

/// Opens the Agents tab, waits until `routed` and `old` said what they are, or what is wrong.
fn open_routed_agents(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| {
        ["routed", "old"].iter().all(|id| {
            let about = agent_about(window, id);
            (!about.is_empty() && about != "Checking…" && about != "Not checked yet")
                || window.try_find(format!("agent-problem-{id}")).is_some()
        })
    });
}

#[gpui_kit::test]
fn an_agent_through_a_provider_says_so_and_its_tab_offers_the_choice(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_routed_agents(&dir, &setup.vault, true);
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            agent_about(window, "routed"),
            "Through Acme gateway · claude-a, claude-b",
            "the provider, not the agent's own `unauthenticated`"
        );
        assert_eq!(agent_about(window, "old"), "Sign-in managed by Old · ACP 1, deprecated");
    })
    .unwrap();

    click(cx, window, agent_row("routed"));
    wait_until(cx, window, |window, _| {
        said(window, child_of("access-provider-acme", "description")).is_some_and(|said| said.contains("claude-a"))
    });
    cx.update_window(window, |_, window, _| {
        let card = window.find("access-provider-acme");
        assert_eq!(
            (card.role(), card.label()),
            (Some(Role::RadioButton), Some("Acme gateway"))
        );
        assert_eq!(card.selected(), Some(true));
        assert_eq!(
            said(window, child_of("access-provider-acme", "description")).as_deref(),
            Some("Anthropic API · claude-a, claude-b, as the provider lists them")
        );
        let own = window.find("access-own");
        assert_eq!((own.label(), own.selected()), (Some("Its own sign-in"), Some(false)));
        assert_eq!(
            said(window, child_of("access-own", "description")).as_deref(),
            Some("Not signed in. Routed signs in with Fake login or Fake terminal login.")
        );
    })
    .unwrap();

    // Its own sign-in: written, the engine started again, the agent asked again.
    click(cx, window, "access-own");
    wait_until(cx, window, |window, _| {
        window.try_find("access-own").and_then(|own| own.selected()) == Some(true)
    });
    assert_eq!(provider_of(&path, "routed"), None);
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("access-provider-acme").selected(), Some(false));
    })
    .unwrap();

    // And back through the provider.
    click(cx, window, "access-provider-acme");
    wait_until(cx, window, |window, _| {
        window.try_find("access-provider-acme").and_then(|card| card.selected()) == Some(true)
    });
    assert_eq!(provider_of(&path, "routed").as_deref(), Some("acme"));
}

#[gpui_kit::test]
fn an_agent_on_its_own_sign_in_says_its_state_in_the_agents(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    write_routed_agents(&dir, &setup.vault, false);
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    cx.update_window(window, |_, window, _| {
        assert_eq!(agent_about(window, "routed"), "Its own sign-in · not signed in");
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agent_taking_no_provider_says_why_there_is_no_choice(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    write_routed_agents(&dir, &setup.vault, false);
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    click(cx, window, agent_row("old"));
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("access-own").is_none(), "no choice to make");
        assert_eq!(window.find("agent-own-sign-in").label(), Some("Its own sign-in"));
        assert_eq!(
            said(window, child_of("agent-own-sign-in", "description")).as_deref(),
            Some("Managed by Old: its providers and logins are set up in Old.")
        );
        assert_eq!(
            said(window, "agent-no-provider").as_deref(),
            Some("Old cannot use a provider of Gargouille's.")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agent_whose_forms_no_provider_speaks_has_only_its_own_sign_in(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    write_routed_agents(&dir, &setup.vault, false);
    // OpenAI's form only: the agent takes Anthropic's.
    std::fs::write(
        dir.0.join("providers.toml"),
        "version = 1\n\n[[provider]]\nid = \"local\"\nname = \"Local models\"\nurl = \"http://localhost:11434\"\nforms = [\"openai\"]\n",
    )
    .unwrap();
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    click(cx, window, agent_row("routed"));
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("access-provider-local").is_none());
        assert_eq!(window.find("access-own").selected(), Some(true));
        assert_eq!(
            said(window, "agent-no-provider").as_deref(),
            Some("None of Gargouille's AI providers speaks an API form Routed takes (anthropic, bedrock, vertex).")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agent_listing_no_provider_it_can_be_set_to_has_only_its_own_sign_in(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_routed_agents(&dir, &setup.vault, false);
    let mut file = gargouille_engine::AgentsFile::open(&path).unwrap();
    file.set_agent(&gargouille_engine::NewAgent {
        id: "empty".into(),
        name: "Empty".into(),
        command: fake_agent().display().to_string(),
        args: ["--protocol", "2", "--providers", "[]"].map(str::to_owned).to_vec(),
        env: Vec::new(),
    })
    .unwrap();
    file.save().unwrap();
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    click(cx, window, agent_row("empty"));
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("access-own").is_none(), "no choice to make");
        assert_eq!(window.find("agent-own-sign-in").label(), Some("Its own sign-in"));
        assert_eq!(
            said(window, "agent-no-provider").as_deref(),
            Some("Empty lists no provider Gargouille can set.")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_agent_set_to_a_provider_it_cannot_take_can_go_back_to_its_own_sign_in(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_routed_agents(&dir, &setup.vault, false);
    // Written by hand, or before the agent went back to ACP 1.
    let mut file = gargouille_engine::AgentsFile::open(&path).unwrap();
    file.set_provider("old", Some("acme")).unwrap();
    file.save().unwrap();
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    click(cx, window, agent_row("old"));
    wait_until(cx, window, |window, _| said(window, "agent-protocol").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("access-provider-acme").selected(), Some(true));
        let own = window.find("access-own");
        assert_eq!((own.role(), own.selected()), (Some(Role::RadioButton), Some(false)));
        let problem = said(window, "agent-access-problem").unwrap_or_default();
        assert!(
            problem.contains("does not let Gargouille set its provider"),
            "{problem}"
        );
    })
    .unwrap();

    click(cx, window, "access-own");
    wait_until(cx, window, |window, _| window.try_find("agent-own-sign-in").is_some());
    assert_eq!(provider_of(&path, "old"), None);
}

#[gpui_kit::test]
fn an_edited_provider_is_told_again_by_the_agents_through_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    write_routed_agents(&dir, &setup.vault, true);
    let (window, _) = open_settings(cx, setup);
    open_routed_agents(cx, window);
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            agent_about(window, "routed"),
            "Through Acme gateway · claude-a, claude-b"
        );
    })
    .unwrap();

    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_some());
    let items = menu_items(cx, window, "provider-more-acme");
    click(cx, window, items[1].1.clone());
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    type_in(cx, window, "provider-name-input", " 2");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());

    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| {
        agent_about(window, "routed") == "Through Acme gateway 2 · claude-a, claude-b"
    });
}
