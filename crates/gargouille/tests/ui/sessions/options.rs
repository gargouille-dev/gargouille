//! A session's config options, commands and usage.

use std::sync::Arc;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use super::{background_header, background_item};
use crate::support::{
    Fake, SOURCES, TempDir, child, choose_in_menu, close_menu, labels, menu_items, open_workspace, painted, send,
    session_model, setup, shown, start_in_folder, tab_to, wait_until, write_agents, write_in_composer,
};

/// Asserts that the menu open shows `title` over its entry `first`: a title, not an item.
fn assert_titled(cx: &mut TestAppContext, window: AnyWindowHandle, title: &str, first: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let heading = window.find_by_label(title);
        assert_ne!(heading.role(), Some(Role::MenuItem), "{title} is no item");
        let entry = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some(first))
            .expect("the entry is in the menu");
        assert!(
            heading.bounds().bottom() <= entry.bounds().top(),
            "{title} over {first}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_config_option_set_reaches_the_agent_and_the_one_depending_on_it_follows(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--config-options"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);

    // The agent and its model on one picker; every other option in one menu after it, which
    // says the first choice and the switches on.
    wait_until(cx, window, |window, _| {
        window
            .try_find("session-config-model")
            .is_some_and(|picker| picker.label() == Some("Fake · Fast"))
    });
    cx.update_window(window, |_, window, _| {
        let x = |id: &str| window.find(id.to_owned()).bounds().origin.x;
        assert!(x("session-config-model") < x("session-settings"));
        assert_eq!(window.find("session-settings").label(), Some("LOW"));
        assert!(
            window.try_find("session-config-effort").is_none(),
            "no picker of its own"
        );
        assert!(window.try_find("session-config-fast").is_none(), "no toggle of its own");
    })
    .unwrap();
    // Each choice a titled section, then the switches. A title is drawn, not an item.
    assert_eq!(
        labels(&menu_items(cx, window, "session-settings")),
        ["LOW", "MEDIUM", "Fast mode"]
    );
    assert_titled(cx, window, "Effort", "LOW");
    close_menu(cx, window);

    // The model changed: the agent answers with every option, the efforts the model offers.
    let models = menu_items(cx, window, "session-config-model");
    // In the agent's groups, under their headers.
    assert_eq!(labels(&models), ["Fast", "Smart"]);
    assert_titled(cx, window, "Recommended", "Fast");
    assert_titled(cx, window, "More", "Smart");
    choose_in_menu(cx, window, &models, "Smart");
    wait_until(cx, window, |window, _| {
        window.find("session-config-model").label() == Some("Fake · Smart")
    });
    assert_eq!(
        labels(&menu_items(cx, window, "session-settings")),
        ["LOW", "MEDIUM", "HIGH", "Fast mode"]
    );
    assert_titled(cx, window, "Effort", "LOW");
    close_menu(cx, window);

    // A boolean: a switch of the menu.
    let items = menu_items(cx, window, "session-settings");
    choose_in_menu(cx, window, &items, "Fast mode");
    wait_until(cx, window, |window, _| {
        window.find("session-settings").label() == Some("LOW · Fast mode")
    });

    // The agent drops an option and adds one: the menu follows.
    send(cx, window, &workspace, key, "config-fewer");
    wait_until(cx, window, |window, _| {
        window.find("session-settings").label() == Some("Fast mode")
    });
    assert_eq!(
        labels(&menu_items(cx, window, "session-settings")),
        ["Fast mode", "Verbose"]
    );
    close_menu(cx, window);
}

#[gpui_kit::test]
fn a_config_option_the_agent_refuses_says_why(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--config-options", "--crash-on-set-config"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    start_in_folder(cx, window, &workspace, &dir.0);
    wait_until(cx, window, |window, _| window.try_find("session-settings").is_some());

    let items = menu_items(cx, window, "session-settings");
    choose_in_menu(cx, window, &items, "Fast mode");
    let problem = gpui_kit::ElementId::from(("session-problem", 0usize));
    wait_until(cx, window, |window, _| window.try_find(problem.clone()).is_some());
    cx.update_window(window, |_, window, _| {
        let alert = window.find(problem.clone());
        assert_eq!(alert.role(), Some(Role::Alert));
        let said = alert.label().unwrap_or_default();
        assert!(said.starts_with("Fast mode could not be changed: "), "{said}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_agents_commands_are_offered_after_a_slash_and_sent_as_text(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    let model = session_model(cx, &workspace, key);

    // The agent offers `/echo` and `/review`, then only `/echo`.
    send(cx, window, &workspace, key, "commands");
    // Its transcript is written after the turn's end is told.
    wait_until(cx, window, |_, cx| model.read(cx).commands().len() == 1);
    write_in_composer(cx, window, &workspace, key, "/");
    wait_until(cx, window, |window, _| painted(window).contains("/echo"));
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(text.contains("Say it again"), "what it does: {text}");
        assert!(!text.contains("/review"), "no longer offered: {text}");
    })
    .unwrap();
    // Enter picks it; the rest is written after it, and sent as text.
    cx.update_window(window, |_, window, cx| {
        window.press("enter", cx);
        window.input("hi there", cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| {
            matches!(
                &entry.entry,
                gargouille_model::agent::Entry::Message {
                    role: gargouille_model::agent::MessageRole::User,
                    text,
                    ..
                } if text == "/echo hi there"
            )
        })
    });
    // `/echo <text>` says the text.
    wait_until(cx, window, |_, cx| {
        model.read(cx).entries().iter().any(|entry| {
            matches!(
                &entry.entry,
                gargouille_model::agent::Entry::Message {
                    role: gargouille_model::agent::MessageRole::Agent,
                    text,
                    ..
                } if text == "hi there"
            )
        })
    });
}

#[gpui_kit::test]
fn the_context_used_and_the_cost_show_once_the_agent_tells(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    assert!(!shown(cx, window, "session-usage"), "not told yet");

    // Told with a cost, then without: ACP v1 tells the whole usage, so no cost any more.
    send(cx, window, &workspace, key, "usage");
    wait_until(cx, window, |window, _| {
        window
            .try_find("session-usage")
            .is_some_and(|usage| usage.label() == Some("Context: 27% · 54,000 of 200,000 tokens"))
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("session-usage").role(), Some(Role::Status));
        let text = painted(window);
        assert!(text.contains("54,000 of 200,000 tokens"), "in the details: {text}");
        assert!(!text.contains('$'), "no cost: {text}");
    })
    .unwrap();
    // With a cost (its sub-agents' included).
    send(cx, window, &workspace, key, "subagents");
    wait_until(cx, window, |window, _| {
        window
            .try_find("session-usage")
            .is_some_and(|usage| usage.label() == Some("Context: 25% · 50,000 of 200,000 tokens; cost $1.20"))
    });
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(text.contains("25% · $1.20"), "by the composer: {text}");
        assert!(text.lines().any(|line| line == "$1.20"), "in the details: {text}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_keyboard_reaches_the_config_options_and_the_background_work(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &["--config-options", "--protocol", "2"]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_folder(cx, window, &workspace, &dir.0);
    send(cx, window, &workspace, key, "background-terminal");
    let terminal = "background-terminal-term-1";
    background_item(cx, window, terminal);

    for id in [
        background_header(),
        child(terminal, "output"),
        child(terminal, "stop"),
        "session-config-model".into(),
        "session-settings".into(),
    ] {
        tab_to(cx, window, &id);
    }
    // Enter on the output's button opens it.
    tab_to(cx, window, &child(terminal, "output"));
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(child(terminal, "text")).is_some()
    });
}
