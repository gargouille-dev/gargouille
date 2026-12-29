//! Settings › Connections: added, tested, removed; their tokens.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use gargouille::Vault;
use gargouille_engine::TokenStore;
use gargouille_model::Reason;
use gargouille_source::{ConnectionConfig, Connector, FeedKind, Secrets, SourceKind};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, Role, TestAppContext, Window};

use super::{TOKEN_SOURCES, open_add_dialog, open_settings};
use crate::support::{
    Fake, FakeKind, FakeVault, SECONDARY, SOURCES, TempDir, child_of, click, close_menu, close_settings,
    connection_row, dialog_action, engine_of, entry, focused, key, labels, menu_items, open_connection, open_workspace,
    press, row_id, said, settings_row, settings_shown, settings_title, settle, setup, shown, type_in, wait_until,
};

/// A keychain that blocks whoever asks it until it is let answer (or 3 s pass), as macOS's and
/// Windows' do while a prompt waits on the user. The engine's reads answer at once.
#[derive(Default)]
struct SlowVault {
    open: Mutex<bool>,
    opened: std::sync::Condvar,
    /// The calls blocked right now.
    waiting: AtomicU32,
    /// How many tokens the engine read.
    read_by_the_engine: AtomicU32,
}

impl SlowVault {
    fn block(&self) {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let open = self.open.lock().unwrap();
        let _ = self
            .opened
            .wait_timeout_while(open, Duration::from_secs(3), |open| !*open)
            .unwrap();
        self.waiting.fetch_sub(1, Ordering::SeqCst);
    }

    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }

    /// Blocks whoever asks it from now on.
    fn shut(&self) {
        *self.open.lock().unwrap() = false;
    }

    fn waiting(&self) -> u32 {
        self.waiting.load(Ordering::SeqCst)
    }
}

impl TokenStore for SlowVault {
    fn get<'a>(&'a self, _account: &'a str) -> BoxFuture<'a, gargouille_engine::Result<Option<String>>> {
        self.read_by_the_engine.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(Some("t".to_owned())) })
    }
}

impl Vault for SlowVault {
    fn set(&self, _account: String, _secret: String) -> BoxFuture<'static, Result<(), String>> {
        self.block();
        Box::pin(async { Ok(()) })
    }

    fn delete(&self, _account: String) -> BoxFuture<'static, Result<(), String>> {
        self.block();
        Box::pin(async { Ok(()) })
    }

    fn has(&self, _account: String) -> BoxFuture<'static, Result<bool, String>> {
        self.block();
        Box::pin(async { Ok(true) })
    }

    fn read(&self, _account: String) -> BoxFuture<'static, Result<Option<String>, String>> {
        self.block();
        Box::pin(async { Ok(None) })
    }
}

#[gpui_kit::test]
fn a_connection_added_in_the_settings_is_saved_its_token_kept_and_the_engine_takes_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, "# Mine.\nversion = 1\n");
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    let (window, workspace) = open_settings(cx, setup);
    let before = engine_of(cx, &workspace);
    wait_until(cx, window, |window, _| window.try_find("connections-none").is_some());

    open_add_dialog(cx, window);
    // The name is made from the address; a token is pasted.
    type_in(cx, window, "add-url-input", "example.org");
    type_in(cx, window, "add-token-input", "s3cret");
    click(cx, window, dialog_action(1));

    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("example")).is_some() && window.try_find("add-url-input").is_none()
    });
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(
        written.starts_with("# Mine.\nversion = 1\n"),
        "what was there stays: {written}"
    );
    assert!(written.contains("url = \"https://example.org\""), "{written}");
    assert!(written.contains("id = \"example\""), "{written}");
    assert!(!written.contains("s3cret"), "the token is not in the file");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("example")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some("s3cret"));
    cx.run_until_parked();
    wait_until(cx, window, |_, cx| {
        let engine = workspace.read(cx).engine().unwrap();
        engine.connections().iter().any(|connection| connection.id == "example")
    });
    assert_eq!(engine_of(cx, &workspace), before, "the engine that ran");
    assert_eq!(
        settings_title(cx, window).as_deref(),
        Some("Connections"),
        "the settings stay as they were"
    );
    // They open what is new.
    click(cx, window, connection_row("example"));
    wait_until(cx, window, |window, _| window.try_find("account-row").is_some());
    assert_eq!(settings_title(cx, window).as_deref(), Some("example.org"));
}

/// A `fake-cli` in the test's `bin`: `token <host>` prints `token` for `host` (after `delay`
/// seconds), nothing for another; each run leaves a file `ran` next to it.
fn fake_login_cli(dir: &TempDir, host: &str, token: &str, delay: u32) {
    let bin = dir.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let path = bin.join("fake-cli");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\ntouch \"$(dirname \"$0\")/ran\"\nsleep {delay}\n[ \"$*\" = \"token {host}\" ] && echo {token}\nexit 0\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    std::fs::write(
        bin.join("fake-cli.cmd"),
        format!(
            "@echo off\r\necho.>\"%~dp0ran\"\r\nif {delay} GTR 0 ping -n {} 127.0.0.1 >nul\r\nif \"%*\"==\"token {host}\" echo {token}\r\nexit /b 0\r\n",
            delay + 1
        ),
    )
    .unwrap();
}

/// Whether the fake login tool ran.
fn login_cli_ran(dir: &TempDir) -> bool {
    dir.0.join("bin").join("ran").exists()
}

#[gpui_kit::test]
fn a_connection_takes_its_token_from_the_login_of_the_forges_cli(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake_login_cli(&dir, "example.org", "cli-t0ken", 0);
    let setup = setup(&dir, &fake, "version = 1\n");
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("add-auth-choice-0").label(),
            Some("Use your fake-cli login"),
            "offered first, and chosen"
        );
        assert!(window.try_find("add-token-input").is_none(), "nothing to paste");
    })
    .unwrap();
    type_in(cx, window, "add-url-input", "example.org");
    click(cx, window, dialog_action(1));

    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("example")).is_some()
    });
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(written.contains("url = \"https://example.org\""), "{written}");
    assert!(!written.contains("cli-t0ken"), "the token is not in the file");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("example")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some("cli-t0ken"));
}

#[gpui_kit::test]
fn a_cli_without_a_login_for_the_host_adds_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake_login_cli(&dir, "elsewhere.org", "cli-t0ken", 0);
    let setup = setup(&dir, &fake, "version = 1\n");
    let sources = setup.sources.clone();
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    click(cx, window, dialog_action(1));
    let error = child_of("add-auth", "error");
    wait_until(cx, window, |window, _| window.try_find(error.clone()).is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, error.clone()).as_deref(),
            Some("fake-cli has no login for example.org. Log in with fake-cli first, or paste a token.")
        );
        assert!(window.try_find("add-url-input").is_some(), "the dialog stays open");
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&sources).unwrap(),
        "version = 1\n",
        "nothing written"
    );
}

#[gpui_kit::test]
fn the_token_read_from_the_cli_goes_to_the_connection_it_was_read_for(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake_login_cli(&dir, "example.org", "cli-t0ken", 1);
    let setup = setup(&dir, &fake, "version = 1\n");
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(dialog_action(1), cx);
        // Changed while the tool answers: the token read for example.org goes nowhere else.
        window.click("add-url-input", cx);
        window.input(".evil", cx);
    })
    .unwrap();

    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("example")).is_some()
    });
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(written.contains("url = \"https://example.org\""), "{written}");
    assert!(!written.contains("evil"), "{written}");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("example")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some("cli-t0ken"));
}

#[gpui_kit::test]
fn an_invalid_connection_is_refused_before_the_cli_is_asked(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake_login_cli(&dir, "example.org", "cli-t0ken", 0);
    let setup = setup(&dir, &fake, "version = 1\n");
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    // The name is under Advanced.
    click(cx, window, child_of("add-advanced", "header"));
    type_in(cx, window, "add-name-input", " two");
    click(cx, window, dialog_action(1));
    let error = child_of("add-name-field", "error");
    wait_until(cx, window, |window, _| window.try_find(error.clone()).is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, error.clone()).as_deref(),
            Some("The name takes letters, digits, - and _.")
        );
    })
    .unwrap();
    assert!(!login_cli_ran(&dir), "the tool is not asked for an invalid connection");
}

#[gpui_kit::test]
fn no_login_cli_is_offered_when_it_is_not_installed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, "version = 1\n"));
    open_add_dialog(cx, window);
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("add-auth-choice-0").label(), Some("Paste a token"));
        assert_eq!(window.find("add-auth-choice-1").label(), Some("No account"));
        assert!(window.try_find("add-auth-choice-2").is_none());
        assert!(window.try_find("add-token-input").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_connection_is_tested_before_it_is_added_and_the_cli_runs_once(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake_login_cli(&dir, "example.org", "cli-t0ken", 0);
    let setup = setup(&dir, &fake, SOURCES);
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    click(cx, window, "add-test");
    wait_until(cx, window, |window, _| {
        said(window, "add-test-result").as_deref() == Some("Signed in as octo-dev · can write")
    });
    assert!(login_cli_ran(&dir), "the token was read to test it");
    std::fs::remove_file(dir.0.join("bin").join("ran")).unwrap();
    assert!(
        !std::fs::read_to_string(&sources).unwrap().contains("example.org"),
        "a test writes nothing"
    );

    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("example")).is_some()
    });
    assert!(!login_cli_ran(&dir), "the token read for the test is the one added");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("example")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some("cli-t0ken"));
}

/// A forge read only with an account: the fake kind, under another id, without public data.
struct Private(FakeKind);

impl SourceKind for Private {
    fn identity(&self) -> gargouille_model::SourceIdentity {
        gargouille_model::SourceIdentity {
            id: "private",
            ..self.0.identity()
        }
    }

    fn id(&self) -> &'static str {
        "private"
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        self.0.feed_kinds()
    }

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        self.0.connect(connection, secrets)
    }
}

#[gpui_kit::test]
fn a_forge_read_with_an_account_offers_no_public_data(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, "version = 1\n");
    let mut setup = Arc::try_unwrap(setup).ok().unwrap();
    setup.kinds.push(Arc::new(Private(FakeKind(Arc::clone(&fake)))));
    let (window, _) = open_settings(cx, Arc::new(setup));
    open_add_dialog(cx, window);
    click(cx, window, gpui_kit::ElementId::from(("add-kind", 1usize)));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("add-auth-choice-0").is_none(),
            "nothing to choose: a token"
        );
        assert!(window.try_find("add-token-input").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_connection_without_a_token_is_refused(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, "version = 1\n");
    let sources = setup.sources.clone();
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    click(cx, window, dialog_action(1));
    let error = child_of("add-token-field", "error");
    wait_until(cx, window, |window, _| window.try_find(error.clone()).is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(said(window, error.clone()).as_deref(), Some("A token is needed."));
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&sources).unwrap(),
        "version = 1\n",
        "nothing written"
    );
}

#[gpui_kit::test]
fn a_public_connection_is_added_without_a_token(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, "version = 1\n");
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    let (window, _) = open_settings(cx, setup);
    open_add_dialog(cx, window);
    type_in(cx, window, "add-url-input", "example.org");
    click(cx, window, "add-auth-choice-1");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("example")).is_some()
    });
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(written.contains("auth = \"none\""), "{written}");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("example")))
        .unwrap();
    assert_eq!(stored, None);
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "connection-access-example").as_deref(),
            Some("Read only"),
            "public data only"
        );
    })
    .unwrap();
}

/// Closed, the settings follow nothing: they are read as they open.
#[gpui_kit::test]
fn a_connection_gone_while_the_settings_are_closed_gives_way_to_its_section(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let vault = Arc::new(SlowVault::default());
    vault.open();
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, TOKEN_SOURCES)).ok().unwrap();
    setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
    let sources = setup.sources.clone();
    let (window, workspace) = open_settings(cx, Arc::new(setup));
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        vault.waiting() == 0 && window.try_find("write-token-replace").is_some()
    });
    click(cx, window, "write-token-replace");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    type_in(cx, window, "token-input", "new");
    vault.shut();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| vault.waiting() > 0);
    press(cx, window, "escape");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_none());
    close_settings(cx, window);

    // Renamed by hand, read once the token is kept.
    std::fs::write(&sources, TOKEN_SOURCES.replace("\"fake\"\nkind", "\"renamed\"\nkind")).unwrap();
    vault.open();
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).engine().unwrap().connections()[0].id == "renamed"
    });
    click(cx, window, "open-settings");
    wait_until(cx, window, |window, _| window.try_find("connections-page").is_some());
    assert_eq!(settings_title(cx, window).as_deref(), Some("Connections"));
    assert!(shown(cx, window, settings_row("connection/renamed")));
    assert!(!shown(cx, window, settings_row("connection/fake")));
}

/// A connection's token corrected: an item open that could not be read is, with nothing asked.
#[gpui_kit::test]
fn an_item_that_could_not_be_read_is_once_its_connection_changes(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    *fake.refuse_details.lock().unwrap() = Some("the token expired".to_owned());
    let feed = "\n[[feed]]\nid = \"inbox\"\nconnection = \"fake\"\nkind = \"notifications\"\n";
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, &format!("{TOKEN_SOURCES}{feed}")));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    let failed = |cx: &gpui_kit::App| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let item = shell.bridge().read(cx).item_model(&key(1)).unwrap();
        item.read(cx).error().is_some()
    };
    wait_until(cx, window, |_, cx| failed(cx));

    *fake.refuse_details.lock().unwrap() = None;
    click(cx, window, "open-settings");
    wait_until(cx, window, |window, _| window.try_find("connections-page").is_some());
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| window.try_find("write-token-add").is_some());
    click(cx, window, "write-token-add");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    type_in(cx, window, "token-input", "new");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, cx| !failed(cx));
}

#[gpui_kit::test]
fn removing_a_connection_removes_its_feeds_and_tokens_once_confirmed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    cx.update(|_| futures::executor::block_on(vault.set("fake:write".into(), "w".into())))
        .unwrap();
    let (window, _) = open_settings(cx, setup);
    open_connection(cx, window, "fake");

    let items = menu_items(cx, window, "account-more");
    assert_eq!(
        labels(&items),
        ["Remove connection…"],
        "a public connection has no token to replace"
    );
    click(cx, window, items[0].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    assert!(
        std::fs::read_to_string(&sources).unwrap().contains("[[connection]]"),
        "not before confirming"
    );
    click(cx, window, "ok");

    wait_until(cx, window, |window, _| window.try_find("account-row").is_none());
    assert_eq!(
        settings_title(cx, window).as_deref(),
        Some("Connections"),
        "its section stands for it"
    );
    let written = std::fs::read_to_string(&sources).unwrap();
    assert!(
        !written.contains("[[connection]]") && !written.contains("[[feed]]"),
        "{written}"
    );
    wait_until(cx, window, |_, _| {
        !futures::executor::block_on(vault.has("fake:write".into())).unwrap()
    });
}

#[gpui_kit::test]
fn a_connections_row_opens_its_page(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("fake")).is_some()
    });
    cx.update_window(window, |_, window, _| {
        let row = window.find(connection_row("fake"));
        assert_eq!(row.label(), Some("example.com"), "named by its host");
        assert!(
            said(window, "connection-access-fake").as_deref() == Some("Read only"),
            "public data only"
        );
    })
    .unwrap();
    let opened = |cx: &mut TestAppContext| {
        assert_eq!(settings_title(cx, window).as_deref(), Some("example.com"));
        cx.update_window(window, |_, window, _| {
            assert_eq!(
                window.find(settings_row("connection/fake")).selected(),
                Some(true),
                "the tree says where it is"
            );
            assert_eq!(window.find("feed-inbox").label(), Some("inbox"), "its feeds");
        })
        .unwrap();
    };
    open_connection(cx, window, "fake");
    opened(cx);
    // Its chevron opens the same page.
    click(cx, window, settings_row("connections"));
    click(cx, window, "connection-open-fake");
    opened(cx);
}

/// What a page is of is gone: its section stands for it.
#[gpui_kit::test]
fn a_connection_removed_leaves_the_settings_on_its_section(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_connection(cx, window, "fake");
    let before = engine_of(cx, &workspace);
    let items = menu_items(cx, window, "account-more");
    let remove = items.iter().find(|(label, _)| label == "Remove connection…").unwrap();
    click(cx, window, remove.1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| window.try_find("connections-none").is_some());
    assert_eq!(settings_title(cx, window).as_deref(), Some("Connections"));
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(settings_row("connections")).selected(), Some(true));
        assert!(window.try_find(settings_row("connection/fake")).is_none());
    })
    .unwrap();
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).engine().unwrap().connections().is_empty()
    });
    assert_eq!(engine_of(cx, &workspace), before, "the engine that ran");
    assert!(settings_shown(cx, window));
    close_settings(cx, window);
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-,"));
    assert!(settings_shown(cx, window), "the window's keys still reach it");
}

/// A connection without an account has nobody to sign in as: nothing offers to test it (#60),
/// neither its row's menu, nor its tab, nor the add dialog with "no account" chosen.
#[gpui_kit::test]
fn a_public_connection_offers_no_test(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        window.try_find(connection_row("fake")).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.right_click(connection_row("fake"), cx);
    })
    .unwrap();
    let mut items = Vec::new();
    wait_until(cx, window, |window, _| {
        items = window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect();
        !items.is_empty()
    });
    assert!(!items.iter().any(|item| item == "Test connection"), "{items:?}");
    close_menu(cx, window);
    open_connection(cx, window, "fake");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("account-test").is_none(), "no test in its tab");
    })
    .unwrap();

    click(cx, window, settings_row("connections"));
    open_add_dialog(cx, window);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("add-test").is_some(), "a token is tested");
    })
    .unwrap();
    click(cx, window, "add-auth-choice-1");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("add-test").is_none(), "no account, nothing to test");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_connections_error_shows_in_its_row_and_its_token_is_replaced(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.refuse.lock().unwrap() = Some("the token was refused".into());
    let setup = setup(
        &dir,
        &fake,
        "version = 1\n\n[[connection]]\nid = \"fake\"\nkind = \"fake\"\nurl = \"https://example.com\"\n",
    );
    let vault = Arc::clone(&setup.vault);
    cx.update(|_| futures::executor::block_on(vault.set("fake".into(), "old".into())))
        .unwrap();
    let (window, workspace) = open_settings(cx, setup);
    wait_until(cx, window, |window, _| {
        said(window, "connection-problem-fake").as_deref() == Some("the token was refused")
    });
    let before = engine_of(cx, &workspace);
    *fake.refuse.lock().unwrap() = None;
    click(cx, window, "connection-fix-fake");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    assert!(focused(cx, window, &"token-input".into()));
    assert_eq!(
        settings_title(cx, window).as_deref(),
        Some("Connections"),
        "the button does not open the connection too"
    );
    type_in(cx, window, "token-input", "new");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("token-input").is_none() && window.try_find("connection-problem-fake").is_none()
    });
    let stored = cx.update(|_| futures::executor::block_on(vault.get("fake"))).unwrap();
    assert_eq!(stored.as_deref(), Some("new"));
    assert_eq!(engine_of(cx, &workspace), before, "the engine that ran took it");
}

#[gpui_kit::test]
fn the_replace_token_dialog_closes_on_escape_with_the_login_tool_chosen(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake_login_cli(&dir, "example.com", "cli-t0ken", 0);
    *fake.refuse.lock().unwrap() = Some("the token was refused".into());
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    let vault = Arc::clone(&setup.vault);
    cx.update(|_| futures::executor::block_on(vault.set("fake".into(), "old".into())))
        .unwrap();
    let (window, _) = open_settings(cx, setup);
    wait_until(cx, window, |window, _| window.try_find("connection-fix-fake").is_some());
    click(cx, window, "connection-fix-fake");
    wait_until(cx, window, |window, _| window.try_find("token-choice").is_some());
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("token-choice").is_none());
}

/// The keychain may block whoever asks it (#63): the window draws, and goes on drawing, while
/// it is still asked.
#[gpui_kit::test]
fn the_window_never_waits_on_the_keychain(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let vault = Arc::new(SlowVault::default());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, TOKEN_SOURCES)).ok().unwrap();
    setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
    let (window, _) = open_settings(cx, Arc::new(setup));

    // Whether its token is kept is being asked; the window does not wait for the answer.
    wait_until(cx, window, |window, _| {
        vault.waiting() > 0 && window.try_find(connection_row("fake")).is_some()
    });
    vault.open();
    wait_until(cx, window, |_, _| vault.waiting() == 0);
}

/// A form dismissed while it still saves closes nothing else once it is done: not the settings
/// under it.
#[gpui_kit::test]
fn a_form_dismissed_while_it_saves_leaves_the_settings_open(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let vault = Arc::new(SlowVault::default());
    vault.open();
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, TOKEN_SOURCES)).ok().unwrap();
    setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
    let (window, _) = open_settings(cx, Arc::new(setup));
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        vault.waiting() == 0 && window.try_find("write-token-replace").is_some()
    });
    click(cx, window, "write-token-replace");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    type_in(cx, window, "token-input", "new");

    vault.shut();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| vault.waiting() > 0);
    press(cx, window, "escape");
    vault.open();
    wait_until(cx, window, |window, _| {
        vault.waiting() == 0 && window.try_find("token-input").is_none()
    });
    settle(cx);
    assert!(settings_shown(cx, window));
    assert_eq!(settings_title(cx, window).as_deref(), Some("example.com"));
}

/// The keychain keeps the token whether the form is there or not: the engine connects again with it.
#[gpui_kit::test]
fn a_token_whose_form_is_dismissed_while_it_saves_is_used(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let vault = Arc::new(SlowVault::default());
    vault.open();
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, TOKEN_SOURCES)).ok().unwrap();
    setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
    let (window, _) = open_settings(cx, Arc::new(setup));
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        vault.waiting() == 0 && window.try_find("write-token-replace").is_some()
    });
    let tokens_read = || vault.read_by_the_engine.load(Ordering::SeqCst);
    let before = tokens_read();
    click(cx, window, "write-token-replace");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    type_in(cx, window, "token-input", "new");

    vault.shut();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        let save = window.try_find(dialog_action(1));
        vault.waiting() > 0 && save.is_some_and(|save| save.label() == Some("Saving…"))
    });
    press(cx, window, "escape");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_none());
    assert_eq!(tokens_read(), before, "not kept yet");
    vault.open();
    wait_until(cx, window, |_, _| tokens_read() > before);
}

#[gpui_kit::test]
fn a_connection_keeps_its_login_after_a_change(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    let vault = Arc::clone(&setup.vault);
    cx.update(|_| futures::executor::block_on(vault.set("fake".into(), "t".into())))
        .unwrap();
    let (window, _) = open_settings(cx, setup);
    let signed = |window: &Window| {
        said(window, child_of("connection-fake", "description")).is_some_and(|about| about.starts_with("octo-dev"))
            && said(window, "connection-access-fake").as_deref() == Some("Can write")
    };
    wait_until(cx, window, |window, _| signed(window));
    open_connection(cx, window, "fake");
    click(cx, window, "add-feed");
    wait_until(cx, window, |window, _| window.try_find("feed-name").is_some());
    type_in(cx, window, "feed-name", "Team inbox");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("feed-team-inbox").is_some());
    click(cx, window, settings_row("connections"));
    wait_until(cx, window, |window, _| signed(window));
}

/// What connection `fake`'s write token row says under its title.
fn write_row(window: &Window) -> Option<String> {
    said(window, child_of("write-token-row", "description"))
}

/// Whether any element of the window says `text`, in its value or its label.
fn shown_anywhere(window: &Window, text: &str) -> bool {
    window.elements().iter().any(|element| {
        element.value().is_some_and(|value| value.contains(text))
            || element.label().is_some_and(|label| label.contains(text))
    })
}

#[gpui_kit::test]
fn a_write_token_is_added_replaced_and_removed_from_its_row(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    let (sources, vault) = (setup.sources.clone(), Arc::clone(&setup.vault));
    cx.update(|_| futures::executor::block_on(vault.set("fake".into(), "read-only".into())))
        .unwrap();
    let (window, workspace) = open_settings(cx, setup);
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        write_row(window).as_deref() == Some("Uses the read token")
    });
    let get = |account: &str| futures::executor::block_on(vault.get(account)).unwrap();

    // Added: kept under `<id>:write`, the read token untouched, nothing in sources.toml.
    let before = engine_of(cx, &workspace);
    click(cx, window, "write-token-add");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    assert!(focused(cx, window, &"token-input".into()));
    type_in(cx, window, "token-input", "wr1te-one");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("token-input").is_none()
            && write_row(window).is_some_and(|about| about.contains("token in the keychain"))
    });
    assert_eq!(get("fake:write").as_deref(), Some("wr1te-one"));
    assert_eq!(get("fake").as_deref(), Some("read-only"), "the read token stays");
    assert!(
        !std::fs::read_to_string(&sources).unwrap().contains("wr1te"),
        "never in a file"
    );
    cx.run_until_parked();
    assert_eq!(engine_of(cx, &workspace), before, "the engine that ran took it");
    cx.update_window(window, |_, window, _| {
        assert!(!shown_anywhere(window, "wr1te"), "never shown after it was entered");
    })
    .unwrap();

    // Replaced.
    click(cx, window, "write-token-replace");
    wait_until(cx, window, |window, _| window.try_find("token-input").is_some());
    type_in(cx, window, "token-input", "wr1te-two");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("token-input").is_none());
    assert_eq!(get("fake:write").as_deref(), Some("wr1te-two"));

    // Removed, once confirmed: writes use the read token again.
    let items = menu_items(cx, window, "write-token-more");
    assert_eq!(labels(&items), ["Remove write token…"]);
    click(cx, window, items[0].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    assert_eq!(get("fake:write").as_deref(), Some("wr1te-two"), "not before confirming");
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| {
        write_row(window).as_deref() == Some("Uses the read token")
    });
    assert_eq!(get("fake:write"), None);
    assert_eq!(get("fake").as_deref(), Some("read-only"));
}

#[gpui_kit::test]
fn the_test_of_a_connection_says_what_each_token_can_do(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    let vault = Arc::clone(&setup.vault);
    cx.update(|_| futures::executor::block_on(vault.set("fake".into(), "read-only".into())))
        .unwrap();
    let (window, _) = open_settings(cx, setup);
    // The read token alone: it reads, and says what it lacks to act.
    wait_until(cx, window, |window, _| {
        said(window, "connection-access-fake").as_deref() == Some("Read only")
    });
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        said(window, child_of("account-row", "description")).is_some_and(|about| about.ends_with("missing repo"))
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(said(window, "account-access").as_deref(), Some("Read only"));
        assert_eq!(window.find("account-row").label(), Some("octo-dev"));
    })
    .unwrap();

    // A write token that can write: tested too, in its own row; the connection can act.
    cx.update(|_| futures::executor::block_on(vault.set("fake:write".into(), "w".into())))
        .unwrap();
    click(cx, window, "account-test");
    wait_until(cx, window, |window, _| {
        said(window, "write-token-access").as_deref() == Some("Can write")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(write_row(window).as_deref(), Some("octo-dev · token in the keychain"));
        assert_eq!(
            said(window, "account-access").as_deref(),
            Some("Read only"),
            "the read token's own"
        );
        let about = said(window, child_of("account-row", "description")).unwrap();
        assert!(
            !about.contains("missing"),
            "the write token acts, not this one: {about}"
        );
    })
    .unwrap();
    click(cx, window, settings_row("connections"));
    wait_until(cx, window, |window, _| {
        said(window, "connection-access-fake").as_deref() == Some("Can write")
    });

    // A fine-grained write token: its scopes are not guessed.
    cx.update(|_| futures::executor::block_on(vault.set("fake:write".into(), "fine-grained".into())))
        .unwrap();
    open_connection(cx, window, "fake");
    click(cx, window, "account-test");
    wait_until(cx, window, |window, _| {
        said(window, "write-token-access").as_deref() == Some("Fine-grained, scopes not listed")
    });
}

#[gpui_kit::test]
fn a_write_token_says_only_what_acting_needs(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, TOKEN_SOURCES);
    let vault = Arc::clone(&setup.vault);
    for (account, token) in [("fake", "read-only"), ("fake:write", "public-repo")] {
        cx.update(|_| futures::executor::block_on(vault.set(account.into(), token.into())))
            .unwrap();
    }
    let (window, _) = open_settings(cx, setup);
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        said(window, "write-token-access").as_deref() == Some("Can write")
    });
    assert_eq!(
        cx.update_window(window, |_, window, _| write_row(window))
            .unwrap()
            .as_deref(),
        Some("octo-dev · token in the keychain"),
        "what it lacks to read is the read token's business"
    );
}

#[gpui_kit::test]
fn a_feed_the_read_token_cannot_read_is_said_in_the_account_row(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let sources =
        format!("{TOKEN_SOURCES}\n[[feed]]\nid = \"inbox\"\nconnection = \"fake\"\nkind = \"notifications\"\n");
    let setup = setup(&dir, &fake, &sources);
    let vault = Arc::clone(&setup.vault);
    cx.update(|_| futures::executor::block_on(vault.set("fake".into(), "fine-grained".into())))
        .unwrap();
    let (window, _) = open_settings(cx, setup);
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| {
        said(window, "account-problem").as_deref() == Some("Notifications need a classic token")
    });
}

#[gpui_kit::test]
fn removing_a_write_token_and_a_connection_at_once_removes_both(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let sources =
        format!("{TOKEN_SOURCES}\n[[connection]]\nid = \"other\"\nkind = \"fake\"\nurl = \"https://example.net\"\n");
    let vault = Arc::new(FakeVault::default());
    let (held, release) = {
        let (release, held) = futures::channel::oneshot::channel();
        (held, release)
    };
    *vault.2.lock().unwrap() = Some(held);
    for (account, token) in [("fake", "r"), ("fake:write", "w"), ("other", "r"), ("other:write", "w")] {
        vault.0.lock().unwrap().insert(account.into(), token.into());
    }
    let setup = {
        let mut setup = Arc::try_unwrap(setup(&dir, &fake, &sources)).ok().unwrap();
        setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
        Arc::new(setup)
    };
    let (window, _) = open_settings(cx, setup);
    open_connection(cx, window, "fake");
    wait_until(cx, window, |window, _| window.try_find("write-token-more").is_some());
    // The write token's removal waits on the keychain…
    let items = menu_items(cx, window, "write-token-more");
    click(cx, window, items[0].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    // …while another connection goes.
    click(cx, window, settings_row("connections"));
    open_connection(cx, window, "other");
    let items = menu_items(cx, window, "account-more");
    let remove = items
        .iter()
        .find(|(label, _)| label == "Remove connection…")
        .unwrap()
        .1
        .clone();
    click(cx, window, remove);
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    wait_until(cx, window, |_, _| !vault.0.lock().unwrap().contains_key("other:write"));
    release.send(()).unwrap();
    wait_until(cx, window, |_, _| !vault.0.lock().unwrap().contains_key("fake:write"));
    assert!(vault.0.lock().unwrap().contains_key("fake"), "its read token stays");
}
