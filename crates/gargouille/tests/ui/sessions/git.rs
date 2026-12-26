//! Sessions working in git: a bare repository as the forge (a `file://` URL), never the network; a
//! scratch `HOME` and git configuration keep the user's out, for the app's git and for the fake agent's.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::agent::SessionKey;
use gargouille_model::{FeedEntry, Reason};
use gargouille_source::ChangeRequest;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use super::{Forge, open_on_forge_with, same_folder, setting_label, tab_until, write_clone_roots};
use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, child, child_of, choose_in_menu, click, close_menu, engine, entry, fake_agent,
    field_value, in_margin, key, labels, link_row, links_of, margin, menu_items, open_from_its_row, open_items,
    open_items_with, open_pull_request_tab, open_workspace, painted, row_id, send, send_from_start, session_model,
    setup, setup_with_git, shown, start_in_folder, tab_to, tabs, texts_in, value_in, wait_until, write_agents,
    write_first_message, write_in, write_named_agents,
};

/// The window on the fake source reaching `forge` with git, with `entries`; the fake agent (as
/// `fake`, with `args`) running git with the scratch configuration.
fn open_on_forge(
    cx: &mut TestAppContext,
    forge: &Forge,
    entries: Vec<FeedEntry>,
    args: &[&str],
) -> (TempDir, Arc<Fake>, AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    open_on_forge_with(cx, forge, entries, args, |_, _| None)
}

/// A session about pull request 1, started through the engine in a worktree of `forge`'s clone
/// at `at`, opened in its tab.
fn start_in_git(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    forge: &Forge,
    at: gargouille_model::agent::WorktreeAt,
) -> SessionKey {
    use gargouille_model::agent::{SessionAbout, StartOptions, Workplace, WorktreeRequest};
    let engine = engine(cx, workspace);
    let key = futures::executor::block_on(engine.start_session(
        "fake".into(),
        Workplace::Worktree {
            clone: forge.clone(),
            request: WorktreeRequest {
                connection: "fake".into(),
                repository: "acme/widget".into(),
                at,
            },
        },
        StartOptions {
            about: Some(SessionAbout::Item(key(1))),
            ..StartOptions::default()
        },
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

/// Where session `key` works.
fn worktree_of(cx: &mut TestAppContext, workspace: &gpui_kit::Entity<Workspace>, key: SessionKey) -> PathBuf {
    futures::executor::block_on(engine(cx, workspace).worktree(key))
        .unwrap()
        .expect("it works in a worktree")
        .path
}

/// Sends `prompt` from the composer and waits for its turn's end, for the session to show all
/// that the turn stored, and the snapshots it shows to be `snapshots`.
///
/// Neither the state nor the entries alone tell this turn ended: the user's prompt is an entry
/// before the agent's, and the state the session shows may be an earlier turn's `Idle` (or this
/// one's, before the entries the turn stored were read again: they come another way). The
/// composer's stop button does: it shows from the prompt sent until the engine says its turn
/// ended, written; then the entries stored are what the session must show.
fn turn(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    key: SessionKey,
    prompt: &str,
    snapshots: usize,
) {
    let model = session_model(cx, workspace, key);
    send(cx, window, workspace, key, prompt);
    wait_until(cx, window, |window, _| {
        window.try_find(child("session-composer", "stop")).is_none()
    });
    // The last page: an open session holds at least that.
    let last = gargouille_model::agent::Window::Last(gargouille::state::TRANSCRIPT_PAGE);
    let stored = futures::executor::block_on(engine(cx, workspace).session_window(key, last))
        .unwrap()
        .expect("the session is stored")
        .entries;
    wait_until(cx, window, |_, cx| {
        let model = model.read(cx);
        model.entries().ends_with(&stored)
            && matches!(model.state(), Some(gargouille_model::agent::SessionState::Idle { .. }))
            && model.snapshots().len() == snapshots
    });
}

#[gpui_kit::test]
fn an_items_start_has_the_drafts_settings_its_clone_preselected_at_its_pull_requests_head(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    let (_dir, _fake, window, workspace) =
        open_on_forge_with(cx, &forge, vec![entry(1, Reason::ReviewRequested)], &[], |dir, _| {
            write_clone_roots(dir, &[&roots.0]);
            None
        });
    open_pull_request_tab(cx, window, &workspace);
    // The agent once, as the first setting; the item's clone, at the pull request's head.
    wait_until(cx, window, |window, _| {
        window
            .try_find("start-place")
            .and_then(|place| place.label().map(str::to_owned))
            == Some("Where it runs: acme/widget".to_owned())
    });
    assert_eq!(setting_label(cx, window, "start-agent").as_deref(), Some("Agent: Fake"));
    assert_eq!(
        setting_label(cx, window, "start-worktree").as_deref(),
        Some("Worktree: At #1"),
        "a pull request: at its head, unless the user says"
    );
    let agent_buttons = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Button)
                .into_iter()
                .filter(|button| button.label().is_some_and(|label| label.contains("Fake")))
                .count()
        })
        .unwrap();
    assert_eq!(agent_buttons, 1, "no agent picker in the composer");
    let items = menu_items(cx, window, "start-worktree");
    assert_eq!(labels(&items), ["At #1", "New worktree", "Local"]);
    close_menu(cx, window);

    send_from_start(cx, window, "run git rev-parse --show-toplevel");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the item's tab shows its session");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("it works in git");
    assert!(
        same_folder(&worktree.clone, &roots.0.join("widget")),
        "a worktree of the user's clone"
    );
    assert!(worktree.created);
    assert_eq!(
        forge.run(&worktree.path, &["rev-parse", "HEAD"]),
        forge.run(&forge.bare(), &["rev-parse", "refs/pull/1/head"]),
        "at the pull request's head"
    );
    let summary = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| summary.key == key)
        .unwrap();
    assert_eq!(
        summary.about,
        Some(gargouille_model::agent::SessionAbout::Item(self::key(1))),
        "about the item"
    );
}

#[gpui_kit::test]
fn an_items_repository_not_cloned_is_preselected_to_clone_and_cloned_when_its_first_message_goes(
    cx: &mut TestAppContext,
) {
    let forge = Forge::new();
    let roots = TempDir::new();
    let (_dir, _fake, window, workspace) =
        open_on_forge_with(cx, &forge, vec![entry(1, Reason::ReviewRequested)], &[], |dir, _| {
            write_clone_roots(dir, &[&roots.0]);
            None
        });
    open_pull_request_tab(cx, window, &workspace);
    wait_until(cx, window, |window, _| {
        window
            .try_find("start-place")
            .and_then(|place| place.label().map(str::to_owned))
            == Some("Where it runs: acme/widget".to_owned())
    });
    let destination = roots.0.join("fake").join("acme").join("widget");
    // The picker says it is to clone, and where.
    tab_until(cx, window, "start-place", false);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        !window.find_all_by_role(Role::ListBoxOption).is_empty()
    });
    let checked = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .into_iter()
                .filter_map(|option| option.label().map(str::to_owned))
                .find(|label| label.ends_with(", current"))
        })
        .unwrap();
    assert_eq!(
        checked,
        Some(format!("Clone acme/widget into {}, current", destination.display()))
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    assert!(!destination.exists(), "nothing cloned before the first message");

    send_from_start(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the item's tab shows its session");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("it works in git");
    assert!(
        same_folder(&worktree.clone, &destination),
        "cloned under the clone root"
    );
    assert_eq!(
        forge.run(&worktree.path, &["rev-parse", "HEAD"]),
        forge.run(&forge.bare(), &["rev-parse", "refs/pull/1/head"]),
        "at the pull request's head"
    );
}

#[gpui_kit::test]
fn an_item_gargouilles_git_does_not_reach_starts_in_a_scratch_folder_from_its_start(cx: &mut TestAppContext) {
    let (dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    assert_eq!(
        setting_label(cx, window, "start-place").as_deref(),
        Some("Where it runs: Scratch folder")
    );
    assert_eq!(setting_label(cx, window, "start-worktree"), None);
    send_from_start(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the item's tab shows its session");
    let summary = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| summary.key == key)
        .unwrap();
    assert_eq!(
        summary.folder.parent(),
        Some(dir.0.join("sessions").as_path()),
        "a new scratch folder"
    );
}

#[gpui_kit::test]
fn review_comments_for_an_item_not_read_yet_wait_for_its_repository_then_start_there(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let roots = TempDir::new();
    forge.run(
        &roots.0,
        &["clone", "-q", &format!("{}acme/widget.git", forge.base_url()), "widget"],
    );
    let (_dir, _fake, window, workspace) =
        open_on_forge_with(cx, &forge, vec![entry(1, Reason::ReviewRequested)], &[], |dir, _| {
            write_clone_roots(dir, &[&roots.0]);
            None
        });
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(row_id(1)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    // No tab of the item: its model is made now, not read yet, as the comments go.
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
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the item's tab shows its session");
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .expect("in the item's repository, not a scratch folder");
    assert!(same_folder(&worktree.clone, &roots.0.join("widget")));
    assert_eq!(
        forge.run(&worktree.path, &["rev-parse", "HEAD"]),
        forge.run(&forge.bare(), &["rev-parse", "refs/pull/1/head"]),
        "at the pull request's head"
    );
}

#[gpui_kit::test]
fn choosing_another_agent_after_a_refusal_clears_why(cx: &mut TestAppContext) {
    let (dir, window, workspace) = open_items_with(&[1], |dir| {
        let missing = dir.0.join("no-such-agent").display().to_string();
        write_named_agents(
            dir,
            &[
                ("gone", "Gone", &missing),
                ("fake", "Fake", &fake_agent().display().to_string()),
            ],
            "gone",
        );
    })(cx);
    let _ = &dir;
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    send_from_start(cx, window, "keep this");
    wait_until(cx, window, |window, _| {
        window.try_find(gpui_kit::ElementId::from("start-problem")).is_some()
    });
    let items = menu_items(cx, window, "start-agent");
    choose_in_menu(cx, window, &items, "Fake");
    wait_until(cx, window, |window, _| {
        window.find("start-agent").label() == Some("Agent: Fake")
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(gpui_kit::ElementId::from("start-problem")).is_none(),
            "why the last one could not start no longer holds"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_items_session_that_cannot_start_says_why_and_keeps_the_message(cx: &mut TestAppContext) {
    // The agent starts, then fails before any session.
    let (_dir, window, workspace) = open_items_with(&[1], |dir| write_agents(dir, &["--fail-initialize"]))(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("start-place").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    send_from_start(cx, window, "keep this");
    wait_until(cx, window, |window, _| {
        window.try_find(gpui_kit::ElementId::from("start-problem")).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("session-panel").is_none(), "still the item's start");
        assert_eq!(
            window.find(gpui_kit::ElementId::from("start-problem")).role(),
            Some(Role::Alert)
        );
    })
    .unwrap();
    let written = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            field_value(window, "start-composer")
        })
        .unwrap();
    assert_eq!(written, "keep this", "the text stays");
    let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "no session stored");
}

#[gpui_kit::test]
fn the_changes_view_shows_what_the_turns_changed_from_where_it_started(cx: &mut TestAppContext) {
    use gargouille_model::agent::SnapshotPoint::{Base, Now, Snapshot};
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::Change(1),
    );
    let model = session_model(cx, &workspace, key);
    let path = worktree_of(cx, &workspace, key);
    let file = |index: usize| child_of(&format!("session-changes-file-{index}"), "row");

    // Nothing changed yet.
    wait_until(cx, window, |window, _| {
        window.try_find("session-view-changes").is_some()
    });
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("session-changes-none").is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("session-changes").role(), Some(Role::Region));
        assert_eq!(
            window.find("session-changes-from").label(),
            Some("From: where it started")
        );
        assert_eq!(window.find("session-changes-to").label(), Some("To: now"));
    })
    .unwrap();

    // A turn changes a file: from where it started to now, by default.
    std::fs::write(path.join("notes.txt"), "the agent's notes\n").unwrap();
    cx.update_window(window, |_, window, cx| window.click("session-view-conversation", cx))
        .unwrap();
    turn(cx, window, &workspace, key, "hello", 1);
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(file(0))
            .is_some_and(|row| row.label() == Some("notes.txt +1 −0"))
    });
    // Read once more when the snapshot appeared; not when the view is shown again.
    cx.update_window(window, |_, window, cx| {
        window.click("session-view-conversation", cx);
        window.render_frame(cx);
        window.click("session-view-changes", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(
        cx.update(|cx| model.read(cx).diffs_read().to_vec()),
        [(Base, Now), (Base, Now)]
    );

    // Another turn: the view, open, follows.
    std::fs::write(path.join("README.md"), "widget, cached\n").unwrap();
    cx.update_window(window, |_, window, cx| window.click("session-view-conversation", cx))
        .unwrap();
    turn(cx, window, &workspace, key, "hello", 2);
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(file(0))
            .is_some_and(|row| row.label() == Some("README.md +1 −1"))
            && window
                .try_find(file(1))
                .is_some_and(|row| row.label() == Some("notes.txt +1 −0"))
    });

    // From the first snapshot to the second: the second turn's change alone, read once.
    let from = menu_items(cx, window, "session-changes-from");
    assert_eq!(labels(&from), ["Where it started", "Snapshot 1", "Snapshot 2"]);
    cx.update_window(window, |_, window, cx| window.click(from[1].1.clone(), cx))
        .unwrap();
    let to = menu_items(cx, window, "session-changes-to");
    assert_eq!(labels(&to), ["Snapshot 2", "Now"], "only what comes after the start");
    cx.update_window(window, |_, window, cx| window.click(to[0].1.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(file(0))
            .is_some_and(|row| row.label() == Some("README.md +1 −1"))
            && window.try_find(file(1)).is_none()
    });
    let reads = cx.update(|cx| model.read(cx).diffs_read().to_vec());
    assert_eq!(
        reads.iter().filter(|pair| **pair == (Snapshot(1), Snapshot(2))).count(),
        1,
        "{reads:?}"
    );
    // A few files: each shows its patch; a click folds it.
    let diff = child_of("session-changes-file-0", "diff");
    assert_eq!(expanded_of(cx, window, file(0)), Some(true));
    assert!(shown(cx, window, diff.clone()));
    cx.update_window(window, |_, window, cx| window.click(file(0), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(diff.clone()).is_none());
    assert_eq!(expanded_of(cx, window, file(0)), Some(false));
}

/// Whether element `id` says it is expanded.
fn expanded_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: gpui_kit::ElementId) -> Option<bool> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).expanded()
    })
    .unwrap()
}

/// Chooses the point labelled `label` in the changes' picker `picker` (from or to).
fn pick_point(cx: &mut TestAppContext, window: AnyWindowHandle, picker: &str, label: &str) {
    let items = menu_items(cx, window, picker);
    let (_, id) = items
        .iter()
        .find(|(said, _)| said == label)
        .unwrap_or_else(|| panic!("no {label:?} in {:?}", labels(&items)))
        .clone();
    cx.update_window(window, |_, window, cx| window.click(id, cx)).unwrap();
}

/// Waits for the changes to list `count` files.
fn wait_for_files(cx: &mut TestAppContext, window: AnyWindowHandle, count: usize) {
    let row = |index: usize| child_of(&format!("session-changes-file-{index}"), "row");
    wait_until(cx, window, |window, _| {
        window.try_find(row(count - 1)).is_some() && window.try_find(row(count)).is_none()
    });
}

#[gpui_kit::test]
fn each_diff_opens_its_files_by_its_own_count_and_keeps_its_own_folds(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let first = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::Change(1),
    );
    let path = worktree_of(cx, &workspace, first);
    let file = |index: usize| child_of(&format!("session-changes-file-{index}"), "row");
    // One file in the first turn, six more in the second.
    std::fs::write(path.join("a.txt"), "a\n").unwrap();
    turn(cx, window, &workspace, first, "hello", 1);
    for name in ["b", "c", "d", "e", "f", "g"] {
        std::fs::write(path.join(format!("{name}.txt")), format!("{name}\n")).unwrap();
    }
    turn(cx, window, &workspace, first, "hello", 2);

    // Each pair read once: from where it started to now (7 files), from the first snapshot to
    // now (6), from where it started to the first snapshot (1).
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_for_files(cx, window, 7);
    assert_eq!(expanded_of(cx, window, file(0)), Some(false), "many files: folded");
    pick_point(cx, window, "session-changes-from", "Snapshot 1");
    wait_for_files(cx, window, 6);
    pick_point(cx, window, "session-changes-from", "Where it started");
    pick_point(cx, window, "session-changes-to", "Snapshot 1");
    wait_for_files(cx, window, 1);
    assert_eq!(expanded_of(cx, window, file(0)), Some(true), "a few files: open");

    // Back and forth between pairs already read: each keeps its own rule.
    pick_point(cx, window, "session-changes-to", "Now");
    wait_for_files(cx, window, 7);
    assert_eq!(
        expanded_of(cx, window, file(0)),
        Some(false),
        "many files: folded again"
    );
    pick_point(cx, window, "session-changes-to", "Snapshot 1");
    wait_for_files(cx, window, 1);
    assert_eq!(expanded_of(cx, window, file(0)), Some(true), "a few files: open again");

    // A file opened by hand in one pair stays folded in another.
    pick_point(cx, window, "session-changes-to", "Now");
    wait_for_files(cx, window, 7);
    cx.update_window(window, |_, window, cx| window.click(file(0), cx))
        .unwrap();
    assert_eq!(expanded_of(cx, window, file(0)), Some(true));
    pick_point(cx, window, "session-changes-from", "Snapshot 1");
    wait_for_files(cx, window, 6);
    assert_eq!(
        expanded_of(cx, window, file(0)),
        Some(false),
        "not the other pair's fold"
    );
    pick_point(cx, window, "session-changes-from", "Where it started");
    wait_for_files(cx, window, 7);

    // A file folded by hand in one session is open in another's few files.
    pick_point(cx, window, "session-changes-to", "Snapshot 1");
    wait_for_files(cx, window, 1);
    cx.update_window(window, |_, window, cx| window.click(file(0), cx))
        .unwrap();
    assert_eq!(expanded_of(cx, window, file(0)), Some(false));
    let second = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::DefaultBranch,
    );
    std::fs::write(worktree_of(cx, &workspace, second).join("z.txt"), "z\n").unwrap();
    turn(cx, window, &workspace, second, "hello", 1);
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_for_files(cx, window, 1);
    assert_eq!(
        expanded_of(cx, window, file(0)),
        Some(true),
        "not the other session's fold"
    );
}

#[gpui_kit::test]
fn refresh_reads_again_a_diff_that_could_not_be_read(cx: &mut TestAppContext) {
    use gargouille_model::agent::SnapshotPoint::{Base, Snapshot};
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::Change(1),
    );
    let model = session_model(cx, &workspace, key);
    let path = worktree_of(cx, &workspace, key);

    // Asked for before its first snapshot exists: it cannot be read.
    cx.update(|cx| model.update(cx, |model, cx| model.diff(Base, Snapshot(1), cx)));
    wait_until(cx, window, |_, cx| {
        let read = model.update(cx, |model, cx| model.diff(Base, Snapshot(1), cx));
        matches!(read, gargouille::state::DiffRead::Failed(_))
    });
    std::fs::write(path.join("notes.txt"), "the agent's notes\n").unwrap();
    turn(cx, window, &workspace, key, "hello", 1);
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    pick_point(cx, window, "session-changes-to", "Snapshot 1");
    wait_until(cx, window, |window, _| {
        window.try_find("session-changes-failed").is_some()
    });

    // Refresh reads it again: it exists now.
    cx.update_window(window, |_, window, cx| window.click("session-changes-refresh", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find(child_of("session-changes-file-0", "row"))
            .is_some_and(|row| row.label() == Some("notes.txt +1 −0"))
    });
}

/// A snapshot taken without the tab doing anything (background work ending while idle, a turn
/// prompted from elsewhere) reaches the Changes view: its list and the changes to now follow,
/// without Refresh.
#[gpui_kit::test]
fn the_changes_follow_snapshots_the_tab_did_not_ask_for(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &["--protocol", "2"]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::Change(1),
    );
    let model = session_model(cx, &workspace, key);
    let path = worktree_of(cx, &workspace, key);
    let engine = engine(cx, &workspace);
    let row = |index: usize| child_of(&format!("session-changes-file-{index}"), "row");
    wait_until(cx, window, |window, _| {
        window.try_find("session-view-changes").is_some()
    });
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("session-changes-none").is_some()
    });

    // Background work started by a turn prompted through the engine ends while idle, a while
    // after the turn's end: its snapshot comes on its own.
    let go = dir.0.join("go");
    futures::executor::block_on(engine.prompt_text(key, format!("background-write {}", go.display()))).unwrap();
    std::fs::write(&go, "").unwrap();
    wait_until(cx, window, |window, cx| {
        model.read(cx).snapshots().len() == 1
            && window
                .try_find(row(0))
                .is_some_and(|row| row.label() == Some("background-1.txt +1 −0"))
    });

    // A turn prompted from elsewhere that changes a file: its snapshot too.
    std::fs::write(path.join("notes.txt"), "the agent's notes\n").unwrap();
    futures::executor::block_on(engine.prompt_text(key, "hello".into())).unwrap();
    wait_until(cx, window, |window, cx| {
        model.read(cx).snapshots().len() == 2
            && window
                .try_find(row(1))
                .is_some_and(|row| row.label() == Some("notes.txt +1 −0"))
    });
}

#[gpui_kit::test]
fn the_changes_shown_again_do_not_say_the_old_summary_while_reading(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::Change(1),
    );
    let path = worktree_of(cx, &workspace, key);
    std::fs::write(path.join("notes.txt"), "the agent's notes\n").unwrap();
    turn(cx, window, &workspace, key, "hello", 1);
    cx.update_window(window, |_, window, cx| window.click("session-view-changes", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("session-changes-summary").is_some()
    });

    // Hidden, a turn changes the worktree: shown again, it reads now again, without the old
    // summary meanwhile.
    cx.update_window(window, |_, window, cx| window.click("session-view-conversation", cx))
        .unwrap();
    std::fs::write(path.join("README.md"), "widget, cached\n").unwrap();
    turn(cx, window, &workspace, key, "hello", 2);
    cx.update_window(window, |_, window, cx| {
        window.click("session-view-changes", cx);
        window.render_frame(cx);
        assert!(window.try_find("session-changes-reading").is_some());
        assert!(
            window.try_find("session-changes-summary").is_none(),
            "no summary of what it showed before"
        );
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("session-changes-summary").is_some() && painted(window).contains("2 files changed")
    });
}

#[gpui_kit::test]
fn a_link_the_agent_suggests_is_linked_or_dismissed_from_the_details(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);

    send(
        cx,
        window,
        &workspace,
        session,
        "tool opened https://example.com/acme/widget/pull/12 and https://example.com/acme/widget/pull/13",
    );
    let (twelve, thirteen) = (link_row(12), link_row(13));
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&twelve, "link")).is_some()
            && window.try_find(child_of(&thirteen, "dismiss")).is_some()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find(twelve.clone()).label(),
            Some("acme/widget#12, suggested, named by the agent")
        );
        assert_eq!(
            window.find(child_of(&twelve, "link")).label(),
            Some("Link acme/widget#12")
        );
        assert_eq!(
            window.find(child_of(&thirteen, "dismiss")).label(),
            Some("Dismiss acme/widget#13")
        );
    })
    .unwrap();
    // Nothing is linked without the user.
    assert!(
        links_of(cx, &workspace, session)
            .iter()
            .all(|(_, state)| *state == gargouille_model::agent::LinkState::Suggested)
    );

    cx.update_window(window, |_, window, cx| window.click(child_of(&twelve, "link"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&twelve, "link")).is_none() && window.try_find(twelve.clone()).is_some()
    });
    cx.update_window(window, |_, window, cx| window.click(child_of(&thirteen, "dismiss"), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(thirteen.clone()).is_none());
    assert_eq!(
        links_of(cx, &workspace, session),
        [
            (key(12), gargouille_model::agent::LinkState::Linked),
            (key(13), gargouille_model::agent::LinkState::Dismissed),
        ]
    );
    // A linked item shows under the list; its row's Open opens it in its tab.
    cx.update_window(window, |_, window, cx| window.click(twelve.clone(), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.find(twelve.clone()).selected() == Some(true) && window.try_find("item-header").is_some()
    });
    open_from_its_row(cx, window, &twelve);
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#12".to_owned(), true)));
}

/// An item chosen in a session's Linked list is said once: its row names it, its details under
/// the list start with its title (their name still says its reference first).
#[gpui_kit::test]
fn the_item_chosen_in_a_sessions_linked_list_is_not_named_again_above_its_title(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    // In the inbox: read as soon as it is chosen.
    *fake.entries.lock().unwrap() = vec![entry(12, Reason::Mention)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(12)).is_some());
    let session = start_in_folder(cx, window, &workspace, &dir.0);
    send(
        cx,
        window,
        &workspace,
        session,
        "tool opened https://example.com/acme/widget/pull/12",
    );
    let twelve = link_row(12);
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&twelve, "link")).is_some()
    });
    click(cx, window, child_of(&twelve, "link"));
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&twelve, "link")).is_none() && window.try_find(twelve.clone()).is_some()
    });

    click(cx, window, twelve.clone());
    wait_until(cx, window, |window, _| {
        window.find(twelve.clone()).selected() == Some(true)
            && window
                .try_find("item-header")
                .and_then(|header| header.label().map(str::to_owned))
                .is_some_and(|name| name.ends_with("Change 12, Open pull request"))
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let margin = margin();
        let painted = texts_in(window, &margin)
            .iter()
            .filter(|text| text.contains("acme/widget#12"))
            .count();
        // A link paints no text of its own: it is found by its name.
        let links = window
            .elements()
            .iter()
            .filter(|element| element.path().contains(&margin) && element.label() == Some("acme/widget#12"))
            .count();
        assert_eq!((painted, links), (1, 0), "its reference once, in its row");
        assert!(
            window.try_find(child("item-header", "reference")).is_none(),
            "no reference above its title"
        );
        let (header, title) = (
            window.find("item-header").bounds(),
            window.find(child("item-header", "title")).bounds(),
        );
        assert_eq!(title.top(), header.top(), "its title comes first");
        assert_eq!(
            window.find("item-header").label(),
            Some("acme/widget#12, Change 12, Open pull request"),
            "its name still says its reference, and its state"
        );
        assert_eq!(
            window.find(child_of(&twelve, "tab")).label(),
            Some("Open acme/widget#12 in a tab")
        );
    })
    .unwrap();
    // Its tab, one click away on its row.
    click(cx, window, child_of(&twelve, "tab"));
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#12".to_owned(), true)));
}

/// A session about one item that links nothing: no list over the item, so its header names it.
#[gpui_kit::test]
fn a_sessions_item_alone_in_its_margin_keeps_its_reference(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "hello");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    let key = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the session shows in the item's tab");
    // Its item's tab closed, the session opens in a tab of its own, the item in its margin.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    click(cx, window, "place-agents");
    let row = format!("session-row-{}", key.0);
    wait_until(cx, window, |window, _| window.try_find(row.clone()).is_some());
    click(cx, window, row);
    wait_until(cx, window, |window, _| {
        window.try_find("session-panel").is_some() && in_margin(window, &"item-header".into())
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("linked").is_none(), "no list over the item");
        assert_eq!(
            window.find(child_of("item-header", "reference")).label(),
            Some("acme/widget#1"),
            "its header names it"
        );
    })
    .unwrap();
}

/// Where Gargouille clones `acme/widget` of the fake connection, under `dir`.
fn own_clone(dir: &TempDir) -> PathBuf {
    dir.0.join("clones").join("fake").join("acme").join("widget")
}

/// Start with no agent that can start (none configured but the built-in ones, none installed)
/// says so, and clones nothing.
#[gpui_kit::test]
fn starting_without_an_agent_clones_nothing(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.git_base.lock().unwrap() = Some(forge.base_url());
    // An agents file adding none to the built-in ones, which are not installed here.
    let file = gargouille_engine::AgentsFile::open(&dir.0.join("agents.toml")).unwrap();
    file.save().unwrap();
    let (window, workspace) = open_workspace(cx, setup_with_git(&dir, &fake, SOURCES, forge.environment()));
    open_pull_request_tab(cx, window, &workspace);
    wait_until(cx, window, |window, _| {
        window
            .try_find("start-place")
            .and_then(|place| place.label().map(str::to_owned))
            == Some("Where it runs: acme/widget".to_owned())
    });
    send_from_start(cx, window, "hello");
    wait_until(cx, window, |window, _| {
        window.try_find(gpui_kit::ElementId::from("start-problem")).is_some()
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!own_clone(&dir).exists(), "nothing cloned");
}

#[gpui_kit::test]
fn a_session_pushes_and_opens_a_pull_request_on_the_users_click(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (_dir, fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::DefaultBranch,
    );
    let path = worktree_of(cx, &workspace, key);
    std::fs::write(path.join("fix.rs"), "fn fixed() {}\n").unwrap();
    forge.run(&path, &["add", "-A"]);
    forge.run(&path, &["commit", "-qm", "the fix"]);

    wait_until(cx, window, |window, _| window.try_find("session-push").is_some());
    cx.update_window(window, |_, window, cx| window.click("session-push", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("push-branch-input").is_some());
    // The base: the default branch, as the forge says.
    wait_until(cx, window, |window, _| !value_in(window, "push-base-input").is_empty());
    cx.update_window(window, |_, window, _| {
        assert_eq!(value_in(window, "push-base-input"), "main");
    })
    .unwrap();

    // A branch git refuses: said on the branch, nothing pushed.
    write_in(cx, window, "push-branch-input", "-bad");
    cx.update_window(window, |_, window, cx| {
        window.click(gpui_kit::ElementId::from(("dialog-action", 1usize)), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(child("push-branch", "error")).is_some()
    });

    write_in(cx, window, "push-branch-input", "fix-cache");
    write_in(cx, window, "push-title-input", "Fix the cache");
    cx.update_window(window, |_, window, cx| {
        window.click(gpui_kit::ElementId::from(("dialog-action", 2usize)), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-pushed").is_some());
    cx.update_window(window, |_, window, _| {
        let pushed = window.find("session-pushed");
        assert_eq!(pushed.role(), Some(Role::Status));
        assert_eq!(pushed.label(), Some("Pushed to fix-cache, and opened acme/widget#33"));
        assert!(window.try_find("push-branch-input").is_none(), "the form closed");
    })
    .unwrap();
    assert_eq!(
        forge.run(&forge.bare(), &["rev-parse", "refs/heads/fix-cache"]),
        forge.run(&path, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        fake.opened.lock().unwrap().clone(),
        [(
            "acme/widget".to_owned(),
            ChangeRequest {
                head: "fix-cache".into(),
                base: "main".into(),
                title: "Fix the cache".into(),
                body: String::new(),
            }
        )]
    );
    // Linked to the session, and opened in its tab.
    wait_until(cx, window, |window, _| window.try_find(link_row(33)).is_some());
    cx.update_window(window, |_, window, cx| window.click("session-pushed-open", cx))
        .unwrap();
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#33".to_owned(), true)));
}

/// Deleting checks the worktree first: meanwhile its button shows it is busy and a second click
/// asks nothing more; a session deleted meanwhile gets no question at all.
#[gpui_kit::test]
fn one_delete_check_at_a_time_and_none_for_a_session_gone(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::DefaultBranch,
    );

    // Clicked twice before the check answers: busy, and one question.
    cx.update_window(window, |_, window, cx| {
        window.click("session-delete", cx);
        window.render_frame(cx);
        assert_eq!(window.find("session-delete").disabled(), Some(true), "checking");
        window.click("session-delete", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "cancel");
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("ok").is_none(), "a second question");
        assert_ne!(window.find("session-delete").disabled(), Some(true));
    })
    .unwrap();

    // Deleted elsewhere while its check runs: no question.
    cx.update_window(window, |_, window, cx| window.click("session-delete", cx))
        .unwrap();
    futures::executor::block_on(engine(cx, &workspace).delete_session(key)).unwrap();
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("ok").is_none(), "a question about a session gone");
    })
    .unwrap();
}

/// Deleting a session whose worktree holds work not saved says what would be lost (how many
/// files, commits, on which branch) first; Cancel keeps it all. Nothing to lose: the usual
/// question. Either way, confirmed, the worktree goes.
#[gpui_kit::test]
fn deleting_a_session_warns_about_the_work_its_worktree_would_lose(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let key = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::DefaultBranch,
    );
    let worktree = futures::executor::block_on(engine(cx, &workspace).worktree(key))
        .unwrap()
        .unwrap();
    let (path, branch) = (worktree.path, worktree.branch.unwrap());

    // Nothing to lose: the usual question.
    cx.update_window(window, |_, window, cx| window.click("session-delete", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("ok").label(), Some("Delete"));
        let text = painted(window);
        assert!(text.contains("Its conversation is deleted too."), "{text}");
        assert!(!text.contains("would be lost"), "{text}");
    })
    .unwrap();
    click(cx, window, "cancel");
    wait_until(cx, window, |window, _| window.try_find("ok").is_none());

    std::fs::write(path.join("fix.rs"), "fn fixed() {}\n").unwrap();
    forge.run(&path, &["add", "-A"]);
    forge.run(&path, &["commit", "-qm", "the fix"]);
    std::fs::write(path.join("README.md"), "changed\n").unwrap();
    std::fs::write(path.join("notes.txt"), "notes\n").unwrap();
    std::fs::write(path.join("todo.txt"), "todo\n").unwrap();

    cx.update_window(window, |_, window, cx| window.click("session-delete", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("ok").label(), Some("Delete anyway"));
        let text = painted(window);
        assert!(
            text.contains(&format!(
                "1 changed file, 2 untracked files and 1 commit not pushed, on branch {branch}"
            )),
            "{text}"
        );
    })
    .unwrap();
    click(cx, window, "cancel");
    wait_until(cx, window, |window, _| window.try_find("ok").is_none());
    assert!(path.join("notes.txt").exists(), "cancelled: kept");

    cx.update_window(window, |_, window, cx| window.click("session-delete", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("ok").is_some());
    click(cx, window, "ok");
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_none());
    assert!(!path.exists());
}

#[gpui_kit::test]
fn the_keyboard_reaches_the_changes_the_push_and_a_suggested_link(cx: &mut TestAppContext) {
    let forge = Forge::new();
    let (_dir, _fake, window, workspace) = open_on_forge(cx, &forge, Vec::new(), &[]);
    wait_until(cx, window, |window, _| window.try_find("inbox-empty").is_some());
    let session = start_in_git(
        cx,
        window,
        &workspace,
        &forge,
        gargouille_model::agent::WorktreeAt::Change(1),
    );
    turn(
        cx,
        window,
        &workspace,
        session,
        "tool see https://example.com/acme/widget/pull/12",
        0,
    );
    let twelve = link_row(12);
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&twelve, "link")).is_some()
    });

    tab_to(cx, window, &"session-view-changes".into());
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("session-changes").is_some());
    for id in [
        gpui_kit::ElementId::from("session-changes-from"),
        "session-changes-to".into(),
        "session-changes-refresh".into(),
        "session-push".into(),
        child_of(&twelve, "dismiss"),
    ] {
        tab_to(cx, window, &id);
    }
    tab_to(cx, window, &child_of(&twelve, "link"));
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(child_of(&twelve, "link")).is_none()
    });
    assert_eq!(
        links_of(cx, &workspace, session),
        [(key(12), gargouille_model::agent::LinkState::Linked)]
    );
}
