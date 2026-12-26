//! Settings › AI providers, on a fake provider.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille::Vault;
use gargouille_model::Reason;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, Window};

use super::{
    choose_option, open_providers, open_select, open_settings, provider_row, replace_in, select_value, write_providers,
};
use crate::support::{
    FAKE_KEY, Fake, FakeLlm, FakeVault, SOURCES, TempDir, child, child_of, click, dialog_action, engine, engine_of,
    entry, focused, groups_in, labels, menu_items, open_workspace, painted, row_id, said, settings_title, setup, shown,
    type_in, wait_until,
};

/// `providers.toml` with the local model (no key), giving it nothing to do.
const LOCAL_PROVIDER: &str = "version = 1\n\n[[provider]]\nid = \"local\"\nname = \"Local\"\nurl = \"http://localhost:11434\"\nforms = [\"openai\"]\n";

/// What the description of provider `id`'s row says.
fn provider_about(window: &Window, id: &str) -> String {
    said(window, child_of(&provider_row(id), "description")).unwrap_or_default()
}

/// Opens the "add a provider" dialog from the AI providers tab.
fn open_add_provider(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "add-provider");
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
}

#[gpui_kit::test]
fn the_ai_providers_list_their_api_forms_with_the_models_a_test_found(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    write_providers(&dir, &setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    assert_eq!(settings_title(cx, window).as_deref(), Some("AI providers"));
    // Each one is tested once, when the tab shows: what it speaks, with how many models.
    wait_until(cx, window, |window, _| {
        provider_about(window, "acme").contains("models") && provider_about(window, "local").contains("model")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(provider_row("acme")).label(), Some("Acme gateway"));
        assert_eq!(
            provider_about(window, "acme"),
            "llm.example.com · Anthropic API, 2 models · OpenAI API, 3 models"
        );
        assert_eq!(
            provider_about(window, "local"),
            "localhost:11434 · OpenAI API, 1 model · no key"
        );
        assert_eq!(said(window, "provider-used-acme").as_deref(), Some("Not used"));
        assert!(window.try_find("providers-none").is_none());
    })
    .unwrap();
}

/// The browser coming back from the page `url` opened, as OpenRouter sends it: to the callback
/// on this machine, with a code and the state it was given.
fn come_back_from(url: &str) {
    use std::io::{Read as _, Write as _};

    let after = |start: &str| {
        let rest = &url[url.find(start).unwrap_or_else(|| panic!("no {start} in {url}")) + start.len()..];
        rest.split(['&', '%']).next().unwrap().to_owned()
    };
    let (port, state): (u16, String) = (after("localhost%3A").parse().unwrap(), after("&state="));
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .write_all(format!("GET /callback?code=c0de&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
}

#[gpui_kit::test]
fn signing_in_with_openrouter_opens_its_page_and_adds_the_provider_with_its_key(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let vault = Arc::clone(&setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find("providers-none").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("sign-in-openrouter").label(),
            Some("Sign in with OpenRouter")
        );
        assert!(window.try_find("sign-in-cancel").is_none());
        assert!(window.try_find("sign-in-about").is_some());
    })
    .unwrap();

    click(cx, window, "sign-in-openrouter");
    wait_until(cx, window, |window, _| window.try_find("sign-in-waiting").is_some());
    let url = loop {
        if let Some(url) = cx.opened_url() {
            break url;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(
        url.starts_with("https://openrouter.ai/auth?callback_url=http%3A%2F%2Flocalhost%3A"),
        "{url}"
    );
    assert!(url.contains("&code_challenge_method=S256&"), "{url}");
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("sign-in-openrouter").disabled(), Some(true));
        assert!(window.try_find("sign-in-cancel").is_some());
    })
    .unwrap();

    come_back_from(&url);
    // The provider is listed and tested with the key OpenRouter gave.
    wait_until(cx, window, |window, _| {
        window.try_find(provider_row("openrouter")).is_some() && provider_about(window, "openrouter").contains("models")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(provider_row("openrouter")).label(), Some("OpenRouter"));
        assert_eq!(
            provider_about(window, "openrouter"),
            "openrouter.ai/api · OpenAI API, 2 models · signed in"
        );
        // Its mark, not the server icon; and nothing left to sign in to.
        assert_eq!(window.find("provider-mark-openrouter").label(), Some("OpenRouter"));
        assert!(window.try_find("sign-in-waiting").is_none());
        assert!(window.try_find("sign-in-cancel").is_none());
        assert!(window.try_find("sign-in-openrouter").is_none());
        assert!(window.try_find("sign-in-about").is_none());
    })
    .unwrap();

    // Its address and key are the sign-in's: only its name is edited.
    click(cx, window, provider_row("openrouter"));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("provider-signed-in").is_some());
        assert!(window.try_find("provider-url-input").is_none());
        assert!(window.try_find("provider-key-input").is_none());
    })
    .unwrap();
    assert_eq!(
        futures::executor::block_on(vault.get("provider/openrouter"))
            .unwrap()
            .as_deref(),
        Some(FAKE_KEY)
    );
}

#[gpui_kit::test]
fn a_sign_in_with_openrouter_can_be_given_up(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find("providers-none").is_some());
    click(cx, window, "sign-in-openrouter");
    wait_until(cx, window, |window, _| window.try_find("sign-in-cancel").is_some());
    click(cx, window, "sign-in-cancel");
    wait_until(cx, window, |window, _| window.try_find("sign-in-about").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("sign-in-cancel").is_none());
        assert_ne!(window.find("sign-in-openrouter").disabled(), Some(true));
        assert!(window.try_find("providers-none").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn without_a_provider_the_tab_says_so_and_offers_to_add_one(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find("providers-none").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "providers-none").as_deref(),
            Some("No AI provider. Agents use their own sign-in; briefs and suggestions are off.")
        );
        assert!(window.try_find("add-provider").is_some());
        // No model to choose: the briefs' section says what one would do.
        assert_eq!(window.find("brief-model-select").label(), Some("Model"));
        assert_eq!(window.find("brief-model-select").value(), Some("No provider"));
        assert_eq!(window.find("brief-model-select").disabled(), Some(true));
        let text = painted(window);
        assert!(text.contains("Briefs and suggestions"), "{text}");
    })
    .unwrap();
}

/// Opens select `id`, types `search` and confirms the first option it leaves.
fn search_option(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str, search: &str) {
    open_select(cx, window, id);
    cx.update_window(window, |_, window, cx| {
        window.input(search, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
}

/// Waits until the row of `provider` says `label` and `providers.toml` (at `path`) is `written`;
/// the row never says it before the file is written: it follows what is written, not what was
/// chosen.
fn wait_written(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    path: &Path,
    provider: &str,
    label: &str,
    written: impl Fn(&str) -> bool,
) {
    let row = format!("provider-used-{provider}");
    let check = |window: &mut Window| {
        // The row first: it does not change while this runs, the file may.
        let says = said(window, row.clone()).as_deref() == Some(label);
        let text = std::fs::read_to_string(path).unwrap();
        assert!(
            !says || written(&text),
            "{provider} says {label} before the file: {text}"
        );
        says && written(&text)
    };
    // At once, as the choice is made, then until it is written.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        check(window);
    })
    .unwrap();
    wait_until(cx, window, |window, _| check(window));
}

#[gpui_kit::test]
fn a_model_chosen_for_the_briefs_is_written_and_its_provider_says_so(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_providers(&dir, &setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| {
        provider_about(window, "acme").contains("models") && provider_about(window, "local").contains("model")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("brief-model-select").label(), Some("Model"));
        assert_eq!(select_value(window, "brief-model-select").as_deref(), Some("None"));
        assert_eq!(said(window, "provider-used-local").as_deref(), Some("Not used"));
    })
    .unwrap();

    // Found by typing: a gateway lists hundreds.
    search_option(cx, window, "brief-model-select", "small");
    wait_written(cx, window, &path, "local", "Briefs", |text| {
        text.contains("provider = \"local\", model = \"small\"")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            select_value(window, "brief-model-select").as_deref(),
            Some("Local models · small")
        );
    })
    .unwrap();
    for _ in 0..20 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                select_value(window, "brief-model-select").as_deref(),
                Some("Local models · small")
            );
            assert_eq!(said(window, "provider-used-local").as_deref(), Some("Briefs"));
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.starts_with("# Mine.\nversion = 1\n"),
        "the file is changed in place: {text}"
    );
    assert!(
        text.ends_with("[models]\ndefault = { provider = \"local\", model = \"small\", form = \"openai\" }\n"),
        "{text}"
    );
    assert!(!text.contains(FAKE_KEY), "never a key");
    cx.update_window(window, |_, window, _| {
        assert_eq!(said(window, "provider-used-acme").as_deref(), Some("Not used"));
    })
    .unwrap();

    // The models each provider lists, by provider, in the forms' order: None, Acme gateway's
    // claude-a, claude-b (Anthropic), a, b, c (OpenAI), then Local models' small. Two choices
    // in a row: the last one is written, after the first.
    choose_option(cx, window, "brief-model-select", -5);
    choose_option(cx, window, "brief-model-select", 1);
    // The first one written makes acme's row say so; the last one follows it.
    wait_written(cx, window, &path, "acme", "Briefs", |text| {
        text.contains("provider = \"acme\"")
    });
    wait_until(cx, window, |_, _| {
        std::fs::read_to_string(&path).unwrap().contains("claude-b")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(said(window, "provider-used-local").as_deref(), Some("Not used"));
    })
    .unwrap();
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.ends_with("[models]\ndefault = { provider = \"acme\", model = \"claude-b\", form = \"anthropic\" }\n"),
        "{text}"
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            select_value(window, "brief-model-select").as_deref(),
            Some("Acme gateway · claude-b")
        );
    })
    .unwrap();
    choose_option(cx, window, "brief-model-select", -2);
    wait_written(cx, window, &path, "acme", "Not used", |text| !text.contains("[models]"));
}

#[gpui_kit::test]
fn briefs_with_a_model_of_their_own_say_so_under_the_select(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_providers(&dir, &setup.vault);
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(
        "\n[models]\ndefault = { provider = \"acme\", model = \"claude-b\" }\nbrief = { provider = \"local\", model = \"small\" }\n",
    );
    std::fs::write(&path, text).unwrap();
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| {
        said(window, "provider-used-local").as_deref() == Some("Briefs")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            select_value(window, "brief-model-select").as_deref(),
            Some("Acme gateway · claude-b")
        );
        let text = painted(window);
        assert!(
            text.contains("Briefs use Local models · small, set in providers.toml."),
            "{text}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn removing_the_provider_of_the_briefs_says_they_will_be_off(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_providers(&dir, &setup.vault);
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("\n[models]\ndefault = { provider = \"local\", model = \"small\" }\n");
    std::fs::write(&path, text).unwrap();
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| {
        said(window, "provider-used-local").as_deref() == Some("Briefs")
    });

    let items = menu_items(cx, window, "provider-more-acme");
    click(cx, window, items[3].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(
            !painted(window).contains("Briefs and suggestions will be off."),
            "acme writes nothing"
        );
    })
    .unwrap();
    click(cx, window, "cancel");
    wait_until(cx, window, |window, _| window.try_find("ok").is_none());

    let items = menu_items(cx, window, "provider-more-local");
    click(cx, window, items[3].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(
            text.contains("Its key is removed from the system keychain too. Briefs and suggestions will be off."),
            "{text}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn removing_a_provider_counts_the_model_still_being_written(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let vault = Arc::new(FakeVault::default());
    let (release, held) = futures::channel::oneshot::channel::<()>();
    *vault.1.lock().unwrap() = Some(held);
    setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
    let path = write_providers(&dir, &setup.vault);
    let (window, workspace) = open_settings(cx, Arc::new(setup));
    open_providers(cx, window);
    wait_tested(cx, window);

    // Another change holds providers.toml (its key's removal waits): the model chosen waits
    // behind it, and is written before a removal asked now.
    let edit = engine(cx, &workspace).providers().edit(
        gargouille_engine::NewProvider {
            id: "acme".into(),
            name: "Acme gateway".into(),
            url: "https://llm.example.com".into(),
            forms: vec![gargouille_engine::ApiForm::OpenAi],
        },
        gargouille_engine::KeyChange::Remove,
    );
    search_option(cx, window, "brief-model-select", "claude-b");
    cx.run_until_parked();
    assert!(
        !std::fs::read_to_string(&path).unwrap().contains("[models]"),
        "not written yet"
    );

    let items = menu_items(cx, window, "provider-more-acme");
    click(cx, window, items[3].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(text.contains("Briefs and suggestions will be off."), "{text}");
    })
    .unwrap();
    click(cx, window, "cancel");
    drop(release);
    futures::executor::block_on(edit).unwrap();
    wait_until(cx, window, |_, _| {
        std::fs::read_to_string(&path).unwrap().contains("claude-b")
    });
}

#[gpui_kit::test]
fn a_model_chosen_sorts_the_inbox_by_the_agent_without_a_restart(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), LOCAL_PROVIDER).unwrap();
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Mention),
        entry(3, Reason::Subscribed),
        entry(4, Reason::Author),
    ];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let handled = child("inbox-group-dismissed", "header");
    assert!(!shown(cx, window, handled.clone()), "the rules sort it");
    let started = engine_of(cx, &workspace);

    let engine = engine(cx, &workspace);
    let local = gargouille_engine::ModelChoice {
        provider: "local".into(),
        model: "small".into(),
        form: None,
        max_tokens: None,
    };
    futures::executor::block_on(engine.providers().set_model(None, Some(local))).unwrap();
    // Sorted by the agent: its Dismissed group drawn, counting two.
    wait_until(cx, window, |window, _| {
        window.try_find(handled.clone()).is_some() && groups_in(window, &["dismissed"])[0].2 == "2"
    });
    assert_eq!(engine_of(cx, &workspace), started, "the same engine");

    futures::executor::block_on(engine.providers().set_model(None, None)).unwrap();
    wait_until(cx, window, |window, _| window.try_find(handled.clone()).is_none());
}

#[gpui_kit::test]
fn a_provider_is_tested_then_added_its_key_in_the_keychain_only(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let (providers, vault) = (setup.providers.clone(), Arc::clone(&setup.vault));
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);

    open_add_provider(cx, window);
    assert!(
        focused(cx, window, &"provider-name-input".into()),
        "the first field has the focus"
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());

    open_add_provider(cx, window);
    type_in(cx, window, "provider-name-input", "Acme gateway");
    type_in(cx, window, "provider-url-input", "https://llm.example.com/v1");
    type_in(cx, window, "provider-key-input", FAKE_KEY);
    click(cx, window, "provider-test");
    wait_until(cx, window, |window, _| said(window, "provider-test-openai").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "provider-test-anthropic").as_deref(),
            Some("Anthropic API · 2 models")
        );
        assert_eq!(
            said(window, "provider-test-openai").as_deref(),
            Some("OpenAI API · 3 models")
        );
    })
    .unwrap();
    click(cx, window, dialog_action(1));

    wait_until(cx, window, |window, _| {
        window.try_find(provider_row("acme-gateway")).is_some() && window.try_find("provider-name-input").is_none()
    });
    let written = std::fs::read_to_string(&providers).unwrap();
    assert!(written.contains("name = \"Acme gateway\""), "{written}");
    assert!(written.contains("url = \"https://llm.example.com\""), "{written}");
    assert!(
        written.contains("\"openai\"") && written.contains("\"anthropic\""),
        "the forms found: {written}"
    );
    assert!(!written.contains(FAKE_KEY), "the key is not in the file");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("provider/acme-gateway")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some(FAKE_KEY));
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            provider_about(window, "acme-gateway"),
            "llm.example.com · Anthropic API, 2 models · OpenAI API, 3 models"
        );
        let shown = window
            .elements()
            .iter()
            .filter_map(|element| element.value().map(str::to_owned))
            .any(|value| value.contains(FAKE_KEY));
        assert!(!shown, "the key is never shown");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_failed_test_says_why_for_each_api_form(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_settings(cx, setup(&dir, &fake, SOURCES));
    open_providers(cx, window);
    open_add_provider(cx, window);
    type_in(cx, window, "provider-name-input", "Acme gateway");
    type_in(cx, window, "provider-url-input", "https://llm.example.com");
    type_in(cx, window, "provider-key-input", "sk-fake-wrong");
    click(cx, window, "provider-test");
    wait_until(cx, window, |window, _| said(window, "provider-test-openai").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "provider-test-anthropic").as_deref(),
            Some("Anthropic API · the key was refused")
        );
        assert_eq!(
            said(window, "provider-test-openai").as_deref(),
            Some("OpenAI API · the key was refused")
        );
    })
    .unwrap();

    // The local provider speaks one form only; another address is not reachable.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("provider-url-input", cx);
        window.press("secondary-a", cx);
        window.input("http://localhost:11434", cx);
    })
    .unwrap();
    click(cx, window, "provider-test");
    wait_until(cx, window, |window, _| said(window, "provider-test-openai").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said(window, "provider-test-anthropic").as_deref(),
            Some("Anthropic API · not spoken at this address")
        );
        assert_eq!(
            said(window, "provider-test-openai").as_deref(),
            Some("OpenAI API · 1 model")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_edit_keeps_the_key_unless_replaced(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_providers(&dir, &setup.vault);
    let vault = Arc::clone(&setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_some());

    let items = menu_items(cx, window, "provider-more-acme");
    assert_eq!(labels(&items), ["Test connection", "Edit…", "Replace key…", "Remove…"]);
    click(cx, window, items[1].1.clone());
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    assert!(focused(cx, window, &"provider-name-input".into()));
    type_in(cx, window, "provider-name-input", " 2");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        window.try_find("provider-name-input").is_none()
            && window.find(provider_row("acme")).label() == Some("Acme gateway 2")
    });
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.starts_with("# Mine.\n"), "{written}");
    assert!(written.contains("name = \"Acme gateway 2\""), "{written}");
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("provider/acme")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some(FAKE_KEY), "the key is kept");

    // A click on the row edits it too; "Replace key…" has the key's field focused.
    click(cx, window, provider_row("local"));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());
    let items = menu_items(cx, window, "provider-more-acme");
    click(cx, window, items[2].1.clone());
    wait_until(cx, window, |window, _| window.try_find("provider-key-input").is_some());
    assert!(focused(cx, window, &"provider-key-input".into()));
    type_in(cx, window, "provider-key-input", "sk-fake-other");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("provider-key-input").is_none());
    let stored = cx
        .update(|_| futures::executor::block_on(vault.get("provider/acme")))
        .unwrap();
    assert_eq!(stored.as_deref(), Some("sk-fake-other"), "the key is replaced");
}

#[gpui_kit::test]
fn the_more_button_of_a_provider_opens_its_menu_not_its_dialog(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    write_providers(&dir, &setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_some());
    menu_items(cx, window, "provider-more-acme");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("provider-name-input").is_none(),
            "the click stays the button's"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn removing_a_provider_asks_then_removes_its_key(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_providers(&dir, &setup.vault);
    let vault = Arc::clone(&setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_some());

    let items = menu_items(cx, window, "provider-more-acme");
    click(cx, window, items[3].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    assert!(
        std::fs::read_to_string(&path).unwrap().contains("id = \"acme\""),
        "not before confirming"
    );
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains("id = \"acme\""), "{written}");
    assert!(written.contains("id = \"local\""), "{written}");
    wait_until(cx, window, |_, _| {
        !futures::executor::block_on(vault.has("provider/acme".into())).unwrap()
    });
}

/// Waits until each listed provider was tested: its row says how many models it lists.
fn wait_tested(cx: &mut TestAppContext, window: AnyWindowHandle) {
    wait_until(cx, window, |window, _| {
        provider_about(window, "acme").contains("models") && provider_about(window, "local").contains("model")
    });
}

#[gpui_kit::test]
fn an_edit_keeps_the_forms_a_test_found_after_the_list_was_read(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let offline = Arc::new(std::sync::atomic::AtomicBool::new(false));
    setup.llm = Arc::new(FakeLlm {
        offline: Arc::clone(&offline),
        ..FakeLlm::default()
    });
    let path = write_providers(&dir, &setup.vault);
    let (window, _) = open_settings(cx, Arc::new(setup));
    open_providers(cx, window);
    // The test finds Anthropic's form too, which the file did not record.
    wait_tested(cx, window);
    // Offline from now on: no test after the edit records the forms again.
    offline.store(true, Ordering::SeqCst);
    click(cx, window, provider_row("acme"));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    type_in(cx, window, "provider-name-input", " 2");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("name = \"Acme gateway 2\""), "{written}");
    assert!(
        written.contains("\"anthropic\"") && written.contains("\"openai\""),
        "the forms found stay: {written}"
    );
}

#[gpui_kit::test]
fn an_edit_after_a_test_that_could_not_reach_keeps_the_recorded_forms(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let offline = Arc::new(std::sync::atomic::AtomicBool::new(false));
    setup.llm = Arc::new(FakeLlm {
        offline: Arc::clone(&offline),
        ..FakeLlm::default()
    });
    let path = write_providers(&dir, &setup.vault);
    let (window, _) = open_settings(cx, Arc::new(setup));
    open_providers(cx, window);
    wait_tested(cx, window);

    offline.store(true, Ordering::SeqCst);
    click(cx, window, provider_row("acme"));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    click(cx, window, "provider-test");
    wait_until(cx, window, |window, _| {
        said(window, "provider-test-openai").is_some_and(|said| said.contains("cannot be reached"))
    });
    type_in(cx, window, "provider-name-input", " 2");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("name = \"Acme gateway 2\""), "{written}");
    assert!(
        written.contains("\"anthropic\"") && written.contains("\"openai\""),
        "a test that could not ask erases nothing: {written}"
    );
}

#[gpui_kit::test]
fn a_removal_in_flight_when_the_engine_restarts_says_nothing(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let vault = Arc::new(FakeVault::default());
    let (release, held) = futures::channel::oneshot::channel::<()>();
    *vault.1.lock().unwrap() = Some(held);
    setup.vault = Arc::clone(&vault) as Arc<dyn Vault>;
    write_providers(&dir, &setup.vault);
    let (window, workspace) = open_settings(cx, Arc::new(setup));
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_some());

    let items = menu_items(cx, window, "provider-more-acme");
    click(cx, window, items[3].1.clone());
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    // The key's removal waits; the engine starts again meanwhile.
    let before = engine_of(cx, &workspace);
    cx.update(|cx| workspace.update(cx, |workspace, cx| workspace.restart(cx)));
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).engine().map(|engine| Arc::as_ptr(engine) as usize) != before
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let stopped = window.elements().iter().any(|element| {
            [element.label(), element.value()]
                .into_iter()
                .flatten()
                .any(|said| said.contains("the engine stopped"))
        });
        assert!(
            !stopped && window.try_find("notification").is_none(),
            "no error for a removal the restart cut short"
        );
    })
    .unwrap();
    drop(release);
}

#[gpui_kit::test]
fn a_keyed_provider_becomes_keyless_once_its_key_is_removed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = write_providers(&dir, &setup.vault);
    let vault = Arc::clone(&setup.vault);
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find(provider_row("acme")).is_some());

    click(cx, window, provider_row("acme"));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_some());
    replace_in(cx, window, "provider-url-input", "http://localhost:11434");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        said(window, child_of("provider-key-field", "error")).is_some()
    });
    click(cx, window, "provider-key-remove");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("url = \"http://localhost:11434\""), "{written}");
    wait_until(cx, window, |_, _| {
        !futures::executor::block_on(vault.has("provider/acme".into())).unwrap()
    });
    wait_until(cx, window, |window, _| {
        provider_about(window, "acme").contains("no key")
    });
}

#[gpui_kit::test]
fn a_new_provider_takes_an_id_no_other_took_since_the_dialog_opened(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let setup = setup(&dir, &fake, SOURCES);
    let path = setup.providers.clone();
    let (window, _) = open_settings(cx, setup);
    open_providers(cx, window);
    wait_until(cx, window, |window, _| window.try_find("providers-none").is_some());
    open_add_provider(cx, window);
    std::fs::write(
        &path,
        "version = 1\n\n[[provider]]\nid = \"acme-gateway\"\nname = \"Other\"\nurl = \"http://localhost:11434\"\n",
    )
    .unwrap();
    type_in(cx, window, "provider-name-input", "Acme gateway");
    type_in(cx, window, "provider-url-input", "https://llm.example.com");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find("provider-name-input").is_none());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("id = \"acme-gateway-2\""), "{written}");
    assert!(written.contains("name = \"Other\""), "{written}");
}
