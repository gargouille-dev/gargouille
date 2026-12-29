//! The status bar: when the sources were read, how far the briefs are, the version and its menu.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use gargouille::CheckForUpdates;
use gargouille_model::Reason;
use gargouille_update::Updates;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, Window};

use crate::support::{
    BRIEF_PROVIDERS, Fake, FakeLlm, SOURCES, TempDir, asked_details, choose, click, dialog_action, dialog_text, entry,
    forge_actions, menu_items, open, row_id, setup, wait_until, written_by,
};

#[gpui_kit::test]
fn the_status_bar_says_when_the_sources_were_read(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));

    wait_until(cx, window, |window, _| {
        window
            .try_find("status-sync")
            .and_then(|line| line.value().map(str::to_owned))
            .as_deref()
            == Some("Read just now")
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("status-problem").is_none(), "nothing went wrong");
        assert!(window.try_find("status-read-now").is_some());
    })
    .unwrap();
}

/// While a model writes the briefs, the status bar says how far it is (#497); then nothing of it.
#[gpui_kit::test]
fn the_status_bar_says_how_far_the_briefs_are(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let (release, held) = futures::channel::oneshot::channel();
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::new(Mutex::new(Some(held))),
        ..FakeLlm::default()
    });
    let window = open(cx, Arc::new(setup));

    let briefs_line = |window: &Window| {
        window
            .try_find("status-briefs")
            .and_then(|line| line.value().map(str::to_owned))
    };
    wait_until(cx, window, |window, _| {
        briefs_line(window).as_deref() == Some("Writing briefs · 0 of 1")
    });
    release.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("status-briefs").is_none()
            && written_by(window, (row_id(1), "brief")).as_deref() == Some("· Checks failed on a renamed task")
    });
}

/// Briefs the model failed to write are told in the status bar, and written again on Retry (#497).
#[gpui_kit::test]
fn failed_briefs_are_told_and_retried_from_the_status_bar(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let offline = Arc::new(std::sync::atomic::AtomicBool::new(true));
    setup.llm = Arc::new(FakeLlm {
        offline: Arc::clone(&offline),
        ..FakeLlm::default()
    });
    let window = open(cx, Arc::new(setup));

    wait_until(cx, window, |window, _| {
        window
            .try_find("status-briefs")
            .and_then(|line| line.value().map(str::to_owned))
            .as_deref()
            == Some("1 brief failed")
    });
    // Listed where the rules put it (#583), its row says the agent did not place it (#571).
    let marker = (row_id(1), "failed");
    wait_until(cx, window, |window, _| {
        window
            .try_find(marker.clone())
            .is_some_and(|marker| marker.label() == Some("The brief failed"))
    });
    offline.store(false, Ordering::SeqCst);
    click(cx, window, "status-briefs-retry");
    wait_until(cx, window, |window, _| {
        window.try_find("status-briefs").is_none()
            && written_by(window, (row_id(1), "brief")).as_deref() == Some("· Checks failed on a renamed task")
            && window.try_find(marker.clone()).is_none()
    });
}

/// The version's menu, open.
fn version_menu(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle) -> Vec<String> {
    menu_items(cx, window, "status-version")
        .into_iter()
        .map(|(label, _)| label)
        .collect()
}

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

/// The version is at the end of the status bar; its menu copies it and opens its release notes.
#[gpui_kit::test]
fn the_status_bar_ends_with_the_version_and_its_menu(cx: &mut TestAppContext) {
    let version = env!("CARGO_PKG_VERSION");
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));

    wait_until(cx, window, |window, _| {
        window
            .try_find("status-version")
            .is_some_and(|button| button.label() == Some(&format!("Gargouille {version}")))
    });
    assert_eq!(
        version_menu(cx, window),
        ["Check for updates", "Release notes", "Copy the version"]
    );
    choose(cx, window, "Copy the version");
    assert_eq!(copied(cx), Some(format!("Gargouille {version}")));

    version_menu(cx, window);
    choose(cx, window, "Release notes");
    assert_eq!(
        cx.opened_url(),
        Some(format!(
            "https://github.com/gargouille-dev/gargouille/releases/tag/v{version}"
        ))
    );
}

/// Installed by a package manager, the app never updates itself: it gives the command.
#[gpui_kit::test]
fn checking_for_updates_gives_the_package_managers_command(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    setup.updates = Updates::Command("sudo dnf upgrade gargouille");
    let window = open(cx, Arc::new(setup));

    version_menu(cx, window);
    choose(cx, window, "Check for updates");
    wait_until(cx, window, |window, _| window.try_find("update-command").is_some());
    let said = dialog_text(cx, window);
    assert!(said.contains("Your system updates Gargouille"), "{said}");
    assert!(said.contains("sudo dnf upgrade gargouille"), "{said}");
    click(cx, window, dialog_action(1));
    assert_eq!(copied(cx).as_deref(), Some("sudo dnf upgrade gargouille"));
    wait_until(cx, window, |window, _| window.try_find("update-command").is_none());
}

/// Built from source, nothing updates it: it says so.
#[gpui_kit::test]
fn checking_for_updates_says_when_nothing_updates_this_copy(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open(cx, setup(&dir, &fake, SOURCES));

    cx.dispatch_action(window, CheckForUpdates);
    wait_until(cx, window, |window, _| window.try_find(dialog_action(0)).is_some());
    let said = dialog_text(cx, window);
    assert!(said.contains("Nothing updates this copy"), "{said}");
}
