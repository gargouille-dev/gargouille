//! The settings: their dialog, its tree and its search.

mod agents;
mod appearance;
mod connections;
mod feeds;
mod notifications;
mod providers;

use std::path::PathBuf;
use std::sync::Arc;

use gargouille::{Setup, Vault, Workspace};
use gargouille_model::Reason;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window, point};

use crate::support::{
    FAKE_KEY, Fake, SECONDARY, SOURCES, TempDir, click, close_settings, dialog_action, engine_of, entry, fake_agent,
    focused, open_connection, open_workspace, press, rail_selected, row_id, said_by, settings_row, settings_title,
    settle, setup, tab_to, tabs, type_in, wait_until,
};

/// What the warning `id` of the Notifications page says, once it shows.
#[track_caller]
fn warned(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Option<String> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        said_by(window, id)
    })
    .unwrap()
}

/// Opens the main window on `setup`, then the settings, on the Connections.
fn open_settings(cx: &mut TestAppContext, setup: Arc<Setup>) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let (window, workspace) = open_workspace(cx, setup);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("open-settings", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("connections-page").is_some() || window.try_find("settings-unreadable").is_some()
    });
    (window, workspace)
}

/// Opens the "add a connection" dialog from the Connections tab.
fn open_add_dialog(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "add-connection");
    wait_until(cx, window, |window, _| window.try_find("add-url-input").is_some());
}

#[gpui_kit::test]
fn settings_open_from_a_failed_start(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_workspace(cx, setup(&dir, &fake, "[[connection]]\nid = \"x\"\n"));
    for opens in ["engine-failed-settings", "open-settings"] {
        click(cx, window, opens);
        wait_until(cx, window, |window, _| window.try_find("settings-unreadable").is_some());
        press(cx, window, "escape");
        wait_until(cx, window, |window, _| window.try_find("settings-tree").is_none());
        cx.update_window(window, |_, window, _| {
            assert!(
                window.try_find("engine-failed").is_some(),
                "{opens}: the error is still said"
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn the_settings_open_over_the_tabs_and_leave_them_as_they_were(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    let (window, _) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    let (before, windows) = (tabs(cx, window), cx.update(|cx| cx.windows().len()));
    assert_eq!(before.len(), 1);

    // Its keys, twice: the second time changes nothing.
    for _ in 0..2 {
        cx.simulate_keystrokes(window, &format!("{SECONDARY}-,"));
        assert_eq!(settings_title(cx, window).as_deref(), Some("Connections"));
    }
    assert_eq!(cx.update(|cx| cx.windows().len()), windows, "no other window");
    assert!(focused(cx, window, &"settings-search".into()), "ready to search");
    tab_to(cx, window, &"settings-tree".into());
    press(cx, window, "end");
    assert_eq!(settings_title(cx, window).as_deref(), Some("Notifications"));
    close_settings(cx, window);
    assert_eq!(tabs(cx, window), before, "the tabs as they were");
    assert_eq!(rail_selected(cx, window), ["place-inbox"], "and the place");

    // Its button, by the keyboard: the page seen last, the focus back on it once closed.
    tab_to(cx, window, &"open-settings".into());
    press(cx, window, "enter");
    assert_eq!(settings_title(cx, window).as_deref(), Some("Notifications"));
    close_settings(cx, window);
    assert!(focused(cx, window, &"open-settings".into()), "the focus where it was");
}

#[gpui_kit::test]
fn the_settings_tree_lists_the_pages_and_shows_the_one_chosen(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    cx.update_window(window, |_, window, _| {
        let rows: Vec<String> = window
            .find_all_by_role(Role::TreeItem)
            .iter()
            .map(|row| row.label().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(
            rows,
            [
                "Connections",
                "example.com",
                "AI providers",
                "Agents",
                "OpenCode",
                "Claude",
                "Codex",
                "Fake",
                "Old",
                "Broken",
                "Missing",
                "Appearance",
                "Notifications",
            ],
            "all open at first"
        );
        assert_eq!(window.find(settings_row("connections")).selected(), Some(true));
    })
    .unwrap();
    for (row, name, page) in [
        ("providers", "AI providers", "providers-page"),
        ("agents", "Agents", "agents-page"),
        ("agent/fake", "Fake", "agent-page"),
        ("appearance", "Appearance", "appearance-page"),
        ("notifications", "Notifications", "notifications-page"),
        ("connection/fake", "example.com", "connection-page"),
        ("connections", "Connections", "connections-page"),
    ] {
        click(cx, window, settings_row(row));
        assert_eq!(settings_title(cx, window).as_deref(), Some(name));
        cx.update_window(window, |_, window, _| {
            assert!(window.try_find(page).is_some(), "{row}: its page");
            assert_eq!(window.find(settings_row(row)).selected(), Some(true), "{row}");
        })
        .unwrap();
    }
}

/// The rows of the settings' tree, the one chosen marked with a `*`; none when nothing is found.
fn tree_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::TreeItem)
            .iter()
            .map(|row| {
                let label = row.label().unwrap_or_default();
                if row.selected() == Some(true) {
                    format!("*{label}")
                } else {
                    label.to_owned()
                }
            })
            .collect()
    })
    .unwrap()
}

/// Whether something is searched for in the settings.
fn settings_searched(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    tree_rows(cx, window)
        .iter()
        .all(|row| row.trim_start_matches('*') != "AI providers")
}

/// Searches the settings for `text`, instead of what was searched for.
fn search_settings(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    replace_in(cx, window, "settings-search", text);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn searching_the_settings_keeps_what_matches_and_shows_the_best(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    let every_page = tree_rows(cx, window);

    cx.simulate_input(window, "font");
    assert_eq!(
        tree_rows(cx, window),
        ["Appearance", "Text size", "*Code font"],
        "a title that holds it before one its other words find"
    );
    assert_eq!(
        settings_title(cx, window).as_deref(),
        Some("Appearance"),
        "the real page"
    );
    // Up and Down go through the results, the keys still the field's.
    press(cx, window, "up");
    assert_eq!(tree_rows(cx, window), ["Appearance", "*Text size", "Code font"]);
    press(cx, window, "down");
    assert_eq!(tree_rows(cx, window), ["Appearance", "Text size", "*Code font"]);
    assert!(focused(cx, window, &"settings-search".into()));
    cx.simulate_input(window, "x");
    assert_eq!(tree_rows(cx, window), Vec::<String>::new());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("settings-search-none").label(), Some("Nothing found"));
        assert!(window.try_find("appearance-page").is_some(), "the page stays");
    })
    .unwrap();

    // Escape ends the search first, then closes the settings: from the tree too.
    press(cx, window, "escape");
    let pages = |chosen: &str| -> Vec<String> {
        let bare = every_page.iter().map(|row| row.trim_start_matches('*'));
        bare.map(|row| {
            if row == chosen {
                format!("*{row}")
            } else {
                row.to_owned()
            }
        })
        .collect()
    };
    assert_eq!(tree_rows(cx, window), pages("Appearance"), "every page again");
    cx.simulate_input(window, "tray");
    assert_eq!(tree_rows(cx, window), ["Notifications", "*Icon in the system tray"]);
    tab_to(cx, window, &"settings-tree".into());
    press(cx, window, "escape");
    assert_eq!(tree_rows(cx, window), pages("Notifications"));
    close_settings(cx, window);
    click(cx, window, "open-settings");
    assert_eq!(
        tree_rows(cx, window),
        pages("Notifications"),
        "opened again, nothing is searched"
    );
}

#[gpui_kit::test]
fn a_setting_found_is_in_sight_and_changed_there(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(480.0)));
    cx.run_until_parked();
    // The last row of a page taller than the window, the page not shown before.
    cx.simulate_input(window, "reduce");
    assert_eq!(tree_rows(cx, window), ["Appearance", "*Reduce motion"]);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (page, row) = (
            window.find("appearance-page").bounds(),
            window.find("appearance-motion").bounds(),
        );
        assert!(
            row.top() >= page.top() && row.bottom() <= page.bottom(),
            "{row:?} in {page:?}"
        );
    })
    .unwrap();
    click(cx, window, "appearance-motion-switch");
    assert!(settings_file(&dir).appearance.reduce_motion.is_some(), "changed there");
    assert_eq!(
        tree_rows(cx, window),
        ["Appearance", "*Reduce motion"],
        "still searching"
    );
}

/// Two agents' pages have the same settings: going from one's to the other's brings it in sight too.
#[gpui_kit::test]
fn the_same_setting_of_the_next_page_is_in_sight_too(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_agents(cx, window);
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(480.0)));
    cx.run_until_parked();
    search_settings(cx, window, "variables");
    for (agent, page) in [("fake", "Fake"), ("old", "Old"), ("claude", "Claude")] {
        let row = settings_row(&format!("setting/agent-start-variables-setting/agent/{agent}"));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.scroll(
                "settings-tree",
                gpui_kit::ScrollDelta::Pixels(point(Pixels::from(0.0), Pixels::from(200.0))),
                cx,
            );
        })
        .unwrap();
        click(cx, window, row);
        assert_eq!(settings_title(cx, window).as_deref(), Some(page));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let (shown, title) = (
                window.find("agent-page").bounds(),
                window.find("agent-start-variables-title").bounds(),
            );
            assert!(
                title.top() >= shown.top() && title.bottom() <= shown.bottom(),
                "{page}: {title:?} in {shown:?}"
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn the_settings_search_finds_pages_and_never_a_value(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, TOKEN_SOURCES));
    cx.simulate_input(window, "EXAMPLE");
    assert_eq!(
        tree_rows(cx, window),
        ["Connections", "*example.com"],
        "a page, by its name"
    );
    assert_eq!(settings_title(cx, window).as_deref(), Some("example.com"));
    search_settings(cx, window, "gargouille-no-such-agent");
    assert_eq!(tree_rows(cx, window), Vec::<String>::new(), "a command is a value");

    // A link of the page ends the search: the tree says where it leads.
    search_settings(cx, window, "connections");
    assert_eq!(tree_rows(cx, window), ["*Connections"]);
    open_connection(cx, window, "fake");
    assert_eq!(settings_title(cx, window).as_deref(), Some("example.com"));
    assert!(tree_rows(cx, window).len() > 5, "every page again");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(settings_row("connection/fake")).selected(), Some(true));
    })
    .unwrap();
}

/// What a page shows once the engine or its agent answered is found before anyone asked them: the
/// page asks as it is shown.
#[gpui_kit::test]
fn a_setting_is_found_before_its_page_was_ever_shown(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    write_providers(&dir, &setup.vault);
    let (window, workspace) = open_settings(cx, setup);
    let search = |cx: &mut TestAppContext| {
        search_settings(cx, window, "briefs");
        assert_eq!(tree_rows(cx, window), ["AI providers", "*Model"]);
        wait_until(cx, window, |window, _| window.try_find("brief-model-field").is_some());
        search_settings(cx, window, "model access");
        // Not those not installed, which have nothing to say.
        assert_eq!(
            tree_rows(cx, window),
            [
                "Agents",
                "Fake",
                "*Model access",
                "Old",
                "Model access",
                "Broken",
                "Model access"
            ]
        );
        wait_until(cx, window, |window, _| {
            window.try_find("access-section-title").is_some()
        });
    };
    search(cx);
    // A new engine knows nothing again.
    press(cx, window, "escape");
    click(cx, window, settings_row("connections"));
    let before = engine_of(cx, &workspace);
    cx.update(|cx| workspace.update(cx, Workspace::restart));
    wait_until(cx, window, |_, cx| {
        let engine = workspace.read(cx).engine();
        engine.is_some_and(|engine| Some(Arc::as_ptr(engine) as usize) != before)
    });
    search(cx);
}

/// What is found changes with the settings while something is searched for: something found is
/// always chosen, and its page shown.
#[gpui_kit::test]
fn the_settings_found_follow_what_changes(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    // The agent whose page is shown fails to say how it reaches its model: no longer found, the
    // best left is.
    search_settings(cx, window, "model access");
    click(cx, window, settings_row("setting/agent-access/agent/broken"));
    wait_until(cx, window, |window, _| {
        window
            .try_find(settings_row("setting/agent-access/agent/broken"))
            .is_none()
    });
    assert_eq!(
        tree_rows(cx, window),
        ["Agents", "Fake", "*Model access", "Old", "Model access"]
    );
    assert_eq!(settings_title(cx, window).as_deref(), Some("Fake"));

    // Nothing is found, then something is.
    press(cx, window, "escape");
    click(cx, window, settings_row("connections"));
    search_settings(cx, window, "example.org");
    assert_eq!(tree_rows(cx, window), Vec::<String>::new());
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    click(cx, window, "add-auth-choice-1");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("add-url-input").is_none());
    assert_eq!(tree_rows(cx, window), ["Connections", "*example.org"]);
    assert_eq!(settings_title(cx, window).as_deref(), Some("example.org"));
}

/// A setting added to a page and not to its list (`SETTINGS`, `settings_of`) is not found by the
/// search: every row of every page is looked for by its title.
#[gpui_kit::test]
fn every_setting_of_every_page_is_found_by_its_title(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    write_providers(&dir, &setup.vault);
    let (window, _) = open_settings(cx, setup);
    // What the user has, not settings: each is a page of its own, or a line of a setting found
    // whole ("Feeds", "Environment variables").
    let the_users = [
        "account-row",
        "agent-variable-",
        "agent-own-sign-in",
        "default-view-row-",
        "feed-",
        "provider-",
    ];
    let mut seen = 0;
    for (row, name, page) in [
        ("connections", "Connections", "connections-page"),
        ("connection/fake", "example.com", "connection-page"),
        ("providers", "AI providers", "providers-page"),
        ("agents", "Agents", "agents-page"),
        ("agent/fake", "Fake", "agent-page"),
        ("appearance", "Appearance", "appearance-page"),
        ("notifications", "Notifications", "notifications-page"),
    ] {
        click(cx, window, settings_row(row));
        wait_until(cx, window, |window, _| window.try_find(page).is_some());
        settle(cx);
        let titles: Vec<String> = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let page = gpui_kit::ElementId::from(page);
                window
                    .find_all_by_role(Role::ListItem)
                    .iter()
                    .filter(|item| item.path().contains(&page))
                    .filter(|item| {
                        let id = item.path().last().map_or_else(String::new, ToString::to_string);
                        !the_users.iter().any(|users| id.starts_with(users))
                    })
                    .filter_map(|item| item.label().map(str::to_owned))
                    .collect()
            })
            .unwrap();
        for title in titles {
            seen += 1;
            search_settings(cx, window, &title);
            let found = tree_rows(cx, window);
            assert!(
                found.iter().any(|row| row.trim_start_matches('*') == title),
                "{title}: {found:?}"
            );
            assert!(found.iter().any(|row| row == name), "{title}, under {name}: {found:?}");
        }
        if settings_searched(cx, window) {
            press(cx, window, "escape");
        }
    }
    assert!(seen >= 14, "the pages' rows are found by their role: {seen}");
}

#[gpui_kit::test]
fn the_settings_tree_marks_a_connection_that_fails_and_quiets_an_agent_not_installed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_settings_agents(&dir);
    let (window, _) = open_settings(cx, setup(&dir, &fake, TOKEN_SOURCES));
    let about = |window: &Window, row: &str| window.find(settings_row(row)).description().map(str::to_owned);
    // No token is kept for it.
    wait_until(cx, window, |window, _| about(window, "connection/fake").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            about(window, "connection/fake").as_deref(),
            Some("No token in the keychain")
        );
        assert_eq!(about(window, "agent/missing").as_deref(), Some("Not installed"));
        assert_eq!(about(window, "agent/fake"), None);
    })
    .unwrap();
}

/// The text made larger in a window already narrow: the tree and the page both give way, and all
/// of the page is in the dialog.
#[gpui_kit::test]
fn a_page_of_the_settings_is_all_in_sight_with_the_largest_text(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(
        dir.0.join("settings.toml"),
        "version = 1\n\n[appearance]\ntext_size = 18\n",
    )
    .unwrap();
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    assert_eq!(rem(cx, window), Pixels::from(18.));
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(848.0), Pixels::from(480.0)));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (dialog, page) = (
            window.find("large-dialog").bounds(),
            window.find("connections-page").bounds(),
        );
        assert!(page.right() <= dialog.right(), "{page:?} in {dialog:?}");
        assert!(page.size.width > dialog.size.width / 2., "the page has the most of it");
    })
    .unwrap();
}

/// A connection with a token, as the add dialog writes it.
const TOKEN_SOURCES: &str =
    "version = 1\n\n[[connection]]\nid = \"fake\"\nkind = \"fake\"\nurl = \"https://example.com\"\n";

/// An agent's answer to `initialize` that fails it.
const BROKEN: &str = r#"{"error": {"code": -32603, "message": "it broke"}}"#;

/// Writes `agents.toml` in `dir` for the Agents' tests: `fake` (ACP 2, signing in, the default),
/// `old` (ACP 1), `broken` (fails to start), all on the fake agent, and `missing`, not installed.
/// Gargouille's own agents are looked up in the test's `bin` only: never installed, never run.
fn write_settings_agents(dir: &TempDir) -> PathBuf {
    let path = dir.0.join("agents.toml");
    let signed_in = dir.0.join("signed-in").display().to_string();
    let mut file = gargouille_engine::AgentsFile::open(&path).unwrap();
    let fake = fake_agent().display().to_string();
    for (id, name, command, args) in [
        (
            "fake",
            "Fake",
            fake.as_str(),
            vec![
                "--protocol",
                "2",
                "--sign-in",
                signed_in.as_str(),
                "--resume",
                "--list",
                "--image",
            ],
        ),
        ("old", "Old", fake.as_str(), Vec::new()),
        ("broken", "Broken", fake.as_str(), vec!["--initialize-answer", BROKEN]),
        ("missing", "Missing", "gargouille-no-such-agent", Vec::new()),
    ] {
        file.set_agent(&gargouille_engine::NewAgent {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Vec::new(),
        })
        .unwrap();
    }
    file.set_default(Some("fake")).unwrap();
    file.save().unwrap();
    path
}

/// Opens the Agents tab, and waits until each installed agent said what it is.
fn open_agents(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| {
        window.try_find("agents-page").is_some()
            && ["fake", "old", "broken"]
                .iter()
                .all(|id| window.try_find(format!("agent-checking-{id}")).is_none())
    });
}

fn write_providers(dir: &TempDir, vault: &Arc<dyn Vault>) -> PathBuf {
    let path = dir.0.join("providers.toml");
    std::fs::write(
        &path,
        r#"# Mine.
version = 1

[[provider]]
id = "acme"
name = "Acme gateway"
url = "https://llm.example.com"
forms = ["openai"]

[[provider]]
id = "local"
name = "Local models"
url = "http://localhost:11434"
forms = ["openai"]
"#,
    )
    .unwrap();
    futures::executor::block_on(vault.set("provider/acme".into(), FAKE_KEY.into())).unwrap();
    path
}

/// The row of provider `id` in the AI providers tab.
fn provider_row(id: &str) -> String {
    format!("provider-{id}")
}

/// Opens the AI providers tab.
fn open_providers(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, settings_row("providers"));
    wait_until(cx, window, |window, _| window.try_find("providers-page").is_some());
}

/// Opens select `id`, moves `by` options from the one chosen (down, or up when negative) and
/// confirms it, as the keyboard does.
fn choose_option(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str, by: isize) {
    open_select(cx, window, id);
    cx.update_window(window, |_, window, cx| {
        for _ in 0..by.unsigned_abs() {
            window.press(if by < 0 { "up" } else { "down" }, cx);
        }
        window.press("enter", cx);
    })
    .unwrap();
}

fn open_select(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.within(id.to_owned()).click("input", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.find(id.to_owned()).expanded() == Some(true)
    });
}

/// What select `id` shows.
fn select_value(window: &Window, id: &str) -> Option<String> {
    window.find(id.to_owned()).value().map(str::to_owned)
}

/// Replaces what the text field `id` holds with `text`.
fn replace_in(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.press("secondary-a", cx);
        window.input(text, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// What `settings.toml` says, as this build reads it.
fn settings_file(dir: &TempDir) -> gargouille::config::app_settings::AppSettings {
    let written = std::fs::read_to_string(dir.0.join("settings.toml")).unwrap_or_default();
    <gargouille::config::app_settings::AppSettings as gargouille::config::toml_file::VersionedFile>::parse(&written)
        .unwrap_or_else(|_| panic!("settings.toml is read back: {written}"))
        .0
}

/// The rem of the last frame gpui drew of `window` by itself (the test draws none): the text size
/// every token scales from, as gpui-kit's root sets it.
fn rem(cx: &mut TestAppContext, window: AnyWindowHandle) -> gpui_kit::Pixels {
    cx.run_until_parked();
    cx.update_window(window, |_, window, _| window.rem_size()).unwrap()
}
