//! Briefs: on an item's page and in its conversation, the inbox sorted by the agent, without a model.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::{Action, ItemState, Reason, Section, Timestamp};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Pixels, Role, TestAppContext, Window};

use crate::support::{
    BRIEF_PROVIDERS, Fake, FakeLlm, SOURCES, TempDir, asked_details, child, child_of, click, dialog_action, engine,
    entry, forge_actions, groups_in, groups_named, groups_when, key, let_it_save, open, open_menu, open_workspace,
    painted, performed, row_id, said_by, said_label, session_starts, setup, squash, tab_to, toggle_group,
    ui_state_file, wait_until, write_agents, write_first_message, written_by,
};

/// Opens pull request 1, the user's review asked, in its tab; its brief written by the local
/// model when `briefs`, by the rules alone otherwise.
fn open_asked(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    briefs: bool,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    if briefs {
        std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    }
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let (window, workspace) = open_workspace(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        window.try_find("brief").is_some() == briefs && window.try_find("item-action-rerun_failed").is_some()
    });
    (window, workspace)
}

/// [`open_asked`], with briefs.
fn open_with_brief(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    open_asked(cx, dir, fake, true)
}

/// Waits (5 s at most) until the user did `count` things with the briefs of item 1, as the
/// engine recorded them (a brief replaced with nothing done left out); returns each one's kind and
/// detail.
fn outcomes(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
    count: usize,
) -> Vec<(String, Option<String>)> {
    outcomes_until(cx, workspace, |outcomes| outcomes.len() >= count)
}

/// Waits (5 s at most) until what the user did with the briefs of item 1, as the engine recorded
/// it (a brief replaced with nothing done left out), is `done`; returns each one's kind and detail.
fn outcomes_until(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
    done: impl Fn(&[(String, Option<String>)]) -> bool,
) -> Vec<(String, Option<String>)> {
    let engine = cx.update(|cx| Arc::clone(workspace.read(cx).engine().expect("the engine started")));
    for _ in 0..500 {
        cx.run_until_parked();
        let brief = futures::executor::block_on(engine.item(key(1)))
            .unwrap()
            .and_then(|view| view.row.brief)
            .expect("item 1 has a brief");
        // Item 1's briefs, the earlier ones too (the one shown may have been replaced since: its
        // details read): its only ones.
        let outcomes: Vec<(String, Option<String>)> = (1..=brief.id)
            .flat_map(|id| futures::executor::block_on(engine.outcomes(id)).unwrap())
            .filter(|outcome| outcome.kind != "ignored")
            .map(|outcome| (outcome.kind, outcome.detail))
            .collect();
        if done(&outcomes) {
            return outcomes;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the brief's outcomes were never recorded");
}

#[gpui_kit::test]
fn a_brief_tops_the_items_conversation_and_its_row_says_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_with_brief(cx, &dir, &fake);
    cx.update_window(window, |_, window, _| {
        let brief = window.find("brief");
        assert_eq!(brief.role(), Some(Role::Article));
        assert_eq!(brief.label(), Some("Checks failed on a renamed task"));
        assert!(
            brief
                .path()
                .iter()
                .any(|part| part == &gpui_kit::ElementId::from("document")),
            "in the page's reading column"
        );
        assert!(
            !brief
                .path()
                .iter()
                .any(|part| part == &gpui_kit::ElementId::from("item-header")),
            "not in the margin"
        );
        let action = |at: usize| window.find(format!("brief-action-{at}"));
        assert_eq!(action(0).label(), Some("Run the failed ones again"));
        assert_eq!(action(1).label(), Some("Squash and merge"));
        assert_eq!(
            window.find((gpui_kit::ElementId::from("brief"), "up")).label(),
            Some("Good brief")
        );
        assert_eq!(
            window.find((gpui_kit::ElementId::from("brief"), "down")).label(),
            Some("Bad brief")
        );
    })
    .unwrap();
    // Its row says it after where the item is, in place of the reason.
    wait_until(cx, window, |window, _| {
        written_by(window, (row_id(1), "brief")).as_deref() == Some("· Checks failed on a renamed task")
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("inbox-rules-only").is_none(), "briefs are on: no hint");
        assert!(window.try_find("brief-off").is_none());
    })
    .unwrap();
    assert_eq!(performed(&fake), [], "nothing is written before a click");
}

#[gpui_kit::test]
fn a_briefs_actions_go_through_the_engine_asking_first_as_the_panel_does(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_with_brief(cx, &dir, &fake);

    click(cx, window, "brief-action-0");
    wait_until(cx, window, |_, _| {
        performed(&fake) == [Action::RerunFailed { run_id: "900".into() }]
    });
    // One write at a time: the next once the item is read again after it.
    wait_until(cx, window, |window, _| window.try_find("item-action-result").is_some());
    click(cx, window, "brief-action-1");
    // Merging asks first, its commit message in the dialog.
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    assert_eq!(performed(&fake).len(), 1, "merging asks first");
    click(cx, window, dialog_action(0));
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_none());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        outcomes(cx, &workspace, 0),
        [("accepted".to_owned(), Some("rerun_failed".to_owned()))],
        "cancelled: not accepted"
    );
    click(cx, window, "brief-action-1");
    wait_until(cx, window, |window, _| window.try_find(dialog_action(1)).is_some());
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |_, _| performed(&fake).len() == 2);
    assert_eq!(performed(&fake)[1], squash());
    assert_eq!(
        outcomes(cx, &workspace, 2),
        [
            ("accepted".to_owned(), Some("rerun_failed".to_owned())),
            ("accepted".to_owned(), Some("merge".to_owned()))
        ]
    );
}

#[gpui_kit::test]
fn a_briefs_rating_is_recorded(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_with_brief(cx, &dir, &fake);
    click(cx, window, (gpui_kit::ElementId::from("brief"), "up"));
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("Rating kept.")
    });
    // 👎 counts at once, and asks what was wrong; the answer is kept with it.
    click(cx, window, (gpui_kit::ElementId::from("brief"), "down"));
    assert_eq!(
        outcomes(cx, &workspace, 2),
        [("up".to_owned(), None), ("down".to_owned(), None)]
    );
    wait_until(cx, window, |window, _| {
        window.try_find((gpui_kit::ElementId::from("brief"), "wrong")).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        assert_eq!(
            window.find((gpui_kit::ElementId::from("brief"), "wrong")).label(),
            Some("What was wrong?")
        );
        window.input("It missed the failed checks", cx);
    })
    .unwrap();
    click(cx, window, (gpui_kit::ElementId::from("brief"), "wrong-send"));
    wait_until(cx, window, |window, _| {
        window.try_find((gpui_kit::ElementId::from("brief"), "wrong")).is_none()
    });
    let recorded = outcomes_until(cx, &workspace, |outcomes| {
        outcomes.get(1).is_some_and(|(_, detail)| detail.is_some())
    });
    assert_eq!(
        recorded,
        [
            ("up".to_owned(), None),
            ("down".to_owned(), Some("It missed the failed checks".to_owned()))
        ],
        "what was wrong, with the 👎; no outcome added"
    );
    wait_until(cx, window, |window, _| {
        said_by(window, "item-action-result").as_deref() == Some("Answer kept.")
    });
    assert_eq!(performed(&fake), [], "a rating writes nothing at the source");
}

/// The answer to a 👎's "What was wrong?" goes to that 👎, even when the brief it rated was
/// rewritten while the user typed it.
#[gpui_kit::test]
fn a_downs_answer_goes_to_the_brief_rated_though_rewritten_since(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let held_brief = Arc::new(Mutex::new(None));
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::clone(&held_brief),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    // Briefed from its row alone; opened, it is briefed again from its details, held for now.
    wait_until(cx, window, |window, _| {
        written_by(window, (row_id(1), "brief")).as_deref() == Some("· Checks failed on a renamed task")
    });
    let engine = engine(cx, &workspace);
    let brief_id = || {
        futures::executor::block_on(engine.item(key(1)))
            .unwrap()
            .and_then(|view| view.row.brief)
            .map(|brief| brief.id)
    };
    let rated = brief_id().expect("item 1 has a brief");
    let (release, held) = futures::channel::oneshot::channel();
    *held_brief.lock().unwrap() = Some(held);
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("brief").is_some());
    click(cx, window, (gpui_kit::ElementId::from("brief"), "down"));
    wait_until(cx, window, |window, _| {
        window.try_find((gpui_kit::ElementId::from("brief"), "wrong")).is_some()
    });
    cx.update_window(window, |_, window, cx| window.input("It missed the failed checks", cx))
        .unwrap();
    // The next brief lands while the question is open.
    release.send(()).unwrap();
    wait_until(cx, window, |_, _| brief_id().is_some_and(|id| id > rated));
    click(cx, window, (gpui_kit::ElementId::from("brief"), "wrong-send"));
    let recorded = outcomes_until(cx, &workspace, |outcomes| {
        outcomes.iter().any(|(_, detail)| detail.is_some())
    });
    assert_eq!(
        recorded,
        [("down".to_owned(), Some("It missed the failed checks".to_owned()))],
        "the answer is the rated brief's 👎's"
    );
    let rated_outcomes = futures::executor::block_on(engine.outcomes(rated)).unwrap();
    assert_eq!(rated_outcomes.len(), 1, "the 👎 was on the rated brief");
}

/// Opening an item briefed before its details were read (an issue, never read in the background)
/// writes its brief again from them (#581): the card shown stays until the model's next brief
/// replaces it, never gone in between.
#[gpui_kit::test]
fn an_items_brief_stays_shown_while_its_next_one_is_written(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let held_brief = Arc::new(Mutex::new(None));
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::clone(&held_brief),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    // Briefed from its row alone: its details are not read in the background.
    wait_until(cx, window, |window, _| {
        written_by(window, (row_id(1), "brief")).as_deref() == Some("· Checks failed on a renamed task")
    });
    let engine = cx.update(|cx| Arc::clone(workspace.read(cx).engine().expect("the engine started")));
    let brief_id = || {
        futures::executor::block_on(engine.item(key(1)))
            .unwrap()
            .and_then(|view| view.row.brief)
            .map(|brief| brief.id)
    };
    let first = brief_id().expect("item 1 has a brief");
    let bridge = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).bridge().clone());

    // The next answer waits; opened, its details are read and its brief is written again.
    let (release, held) = futures::channel::oneshot::channel();
    *held_brief.lock().unwrap() = Some(held);
    click(cx, window, row_id(1));
    let mut release = Some(release);
    let mut settling: Option<futures::channel::oneshot::Receiver<()>> = None;
    let mut shown = false;
    for _ in 0..1000 {
        cx.run_until_parked();
        let (card, writing) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let writing = window
                    .try_find("status-briefs")
                    .and_then(|line| line.value().map(str::to_owned))
                    .is_some_and(|line| line.starts_with("Writing briefs"));
                (window.try_find("brief").is_some(), writing)
            })
            .unwrap();
        assert!(
            card || !shown,
            "the brief card went away before its next brief replaced it"
        );
        shown |= card;
        if release.is_none() {
            if card && brief_id().is_some_and(|id| id > first) && !writing {
                return;
            }
        } else if let Some(settled) = settling.as_mut() {
            // What the round wrote before its call is drawn: the model answers.
            if shown && settled.try_recv().is_ok_and(|done| done.is_some()) {
                release.take().unwrap().send(()).unwrap();
            }
        } else if writing {
            settling = Some(cx.update(|cx| bridge.update(cx, |bridge, _| bridge.settled())));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the next brief never landed");
}

#[gpui_kit::test]
fn without_a_model_an_items_page_says_briefs_are_off_until_dismissed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_asked(cx, &dir, &fake, false);
    // The rules ran: the row says what they found, in a word; no brief was written, and the page says why.
    let engine = engine(cx, &workspace);
    wait_until(cx, window, |_, _| {
        futures::executor::block_on(engine.inbox(gargouille_engine::InboxQuery::default()))
            .unwrap()
            .rows
            .iter()
            .any(|row| {
                row.brief.as_ref().and_then(|brief| brief.rule) == Some(gargouille_engine::BriefRule::ReviewRequested)
            })
    });
    wait_until(cx, window, |window, _| {
        written_by(window, (row_id(1), "reason")).as_deref() == Some("review requested")
            && window.try_find("brief-off").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("brief").is_none(), "no brief card");
        assert_eq!(written_by(window, (row_id(1), "brief")), None);
        let off = window.find("brief-off");
        assert_eq!(off.role(), Some(Role::Status));
        assert_eq!(
            off.label(),
            Some("Briefs are off: choose a model in Settings › AI providers")
        );
        assert!(inside(window, "brief-off", "item-timeline"), "where the brief goes");
        assert_eq!(window.find("brief-off-action").label(), Some("Open settings"));
    })
    .unwrap();
    // Its button opens the providers' settings.
    click(cx, window, "brief-off-action");
    wait_until(cx, window, |window, _| window.try_find("providers-page").is_some());
    // Dismissed, it is gone, and so is the inbox's hint: the user knows.
    click(cx, window, "place-inbox");
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("brief-off").is_some());
    click(cx, window, "brief-off-close");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("brief-off").is_none(), "dismissed");
        assert!(window.try_find("inbox-rules-only").is_none(), "the inbox's hint too");
    })
    .unwrap();
    let_it_save(cx);
    let written = std::fs::read_to_string(ui_state_file(&dir)).expect("ui.toml is written");
    assert!(written.contains("briefs_off_dismissed = true"), "{written}");
}

/// Sorted by the rules only (no model), the inbox says so under its header, with a way to the
/// settings that change it, until the user dismisses it; dismissed, it stays so (#422).
#[gpui_kit::test]
fn without_a_model_the_inbox_hints_it_is_sorted_by_the_rules_until_dismissed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let setup = setup(&dir, &fake, SOURCES);
    let window = open(cx, Arc::clone(&setup));
    wait_until(cx, window, |window, _| window.try_find("inbox-rules-only").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let hint = window.find("inbox-rules-only");
        assert_eq!(hint.role(), Some(Role::Status));
        assert_eq!(
            hint.label(),
            Some("Sorted by your rules only: choose a model in Settings › AI providers")
        );
        assert!(
            inside(window, "inbox-rules-only", "inbox-panel"),
            "under the inbox's header"
        );
    })
    .unwrap();
    click(cx, window, "inbox-rules-only-action");
    wait_until(cx, window, |window, _| window.try_find("providers-page").is_some());
    click(cx, window, "place-inbox");
    click(cx, window, "inbox-rules-only-close");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inbox-rules-only").is_none(), "dismissed");
    })
    .unwrap();
    let_it_save(cx);
    let written = std::fs::read_to_string(ui_state_file(&dir)).expect("ui.toml is written");
    assert!(written.contains("briefs_off_dismissed = true"), "{written}");

    // The next window reads it: forgotten in memory, only the file says it was dismissed.
    cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| gargouille::config::ui_state::BriefsOffDismissed::set(false, cx));
    let next = open(cx, setup);
    wait_until(cx, next, |window, _| window.try_find(row_id(1)).is_some());
    cx.run_until_parked();
    cx.update_window(next, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inbox-rules-only").is_none(), "still dismissed");
    })
    .unwrap();
}

/// Whether `id` is drawn inside `outer`.
fn inside(window: &Window, id: impl Into<gpui_kit::ElementId>, outer: &'static str) -> bool {
    let outer = gpui_kit::ElementId::from(outer);
    window.find(id).path().iter().any(|part| part == &outer)
}

#[gpui_kit::test]
fn with_no_conversation_the_brief_scrolls_with_where_it_starts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_with_brief(cx, &dir, &fake);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // One timeline: the brief first, where the conversation starts under it.
        assert!(inside(window, "brief", "item-timeline"), "the brief is in the timeline");
        assert!(inside(window, "start", "item-timeline"), "and the start");
        assert!(
            window.find("brief").bounds().bottom() <= window.find("start-composer").bounds().top(),
            "the brief above the start"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn with_no_conversation_the_brief_keeps_its_distance_from_where_it_starts(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, _) = open_with_brief(cx, &dir, &fake);
    // Short: the brief and the start fill the column, no room left to centre the composer in.
    for height in [320.0, 900.0] {
        cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1200.0), Pixels::from(height)));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let gap = gargouille_ui::Conversation::ROW_GAP.rems().to_pixels(window.rem_size());
            let brief = window.find("brief").bounds().bottom();
            // Where the conversation starts, whatever it draws first (a context row, the composer).
            let first = window.find("start").bounds().top();
            assert!(first <= window.find("start-composer").bounds().top());
            assert!(
                first - brief >= gap,
                "the conversation's gap between the brief and the start, {height} px tall: {:?}",
                first - brief
            );
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn the_brief_is_the_first_row_of_the_items_conversation(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    let (window, workspace) = open_with_brief(cx, &dir, &fake);
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| {
        painted(window).contains("Hello, world") && window.try_find("brief").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("start").is_none(), "the conversation took the column");
        // A row of the conversation, scrolling with its turns: before them.
        assert!(
            inside(window, "brief", "session-conversation"),
            "the brief is a row of the conversation"
        );
        let first = (0..10)
            .find_map(|seq| window.try_find(format!("session-message-{seq}")))
            .expect("the first message is drawn");
        assert!(
            window.find("brief").bounds().bottom() <= first.bounds().top(),
            "the brief comes before the turns"
        );
        assert_eq!(window.find("brief").label(), Some("Checks failed on a renamed task"));
    })
    .unwrap();
    // It still rates: the card in the conversation is the item's.
    click(cx, window, (gpui_kit::ElementId::from("brief"), "up"));
    assert_eq!(outcomes(cx, &workspace, 1), [("up".to_owned(), None)]);
}

#[gpui_kit::test]
fn a_brief_written_while_the_conversation_is_open_leads_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    // The model cannot be reached at first: no brief is written.
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let offline = Arc::new(std::sync::atomic::AtomicBool::new(true));
    setup.llm = Arc::new(FakeLlm {
        offline: Arc::clone(&offline),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("item-action-rerun_failed").is_some()
            && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    cx.update_window(window, |_, window, _| assert!(window.try_find("brief").is_none()))
        .unwrap();
    // The model is back and the item changed: its brief is written, the conversation open.
    offline.store(false, Ordering::SeqCst);
    let mut changed = asked_details();
    changed.push(Section::Description("The lint job calls a renamed task.".into()));
    *fake.details.lock().unwrap() = Some(changed);
    click(cx, window, "item-action-rerun_failed");
    wait_until(cx, window, |window, _| window.try_find("brief").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            inside(window, "brief", "session-conversation"),
            "the brief is a row of the conversation"
        );
        let first = (0..10)
            .find_map(|seq| window.try_find(format!("session-message-{seq}")))
            .expect("the first message is drawn");
        assert!(
            window.find("brief").bounds().bottom() <= first.bounds().top(),
            "the brief comes before the turns"
        );
    })
    .unwrap();
}

/// [`asked_details`] with what happened to it, as its source tells: Ada asked the user's review,
/// the user approved, Ada pushed two commits (#411).
fn details_with_events() -> Vec<Section> {
    use gargouille_model::{Happened, ReviewState, SourceEvent};
    let event = |minutes_ago: i64, actor: &str, by_me: bool, what: Happened| SourceEvent {
        actor: actor.into(),
        by_me,
        at: Timestamp(Timestamp::now().0 - minutes_ago * 60_000),
        what,
    };
    let mut details = asked_details();
    details.push(Section::Events(vec![
        event(
            3 * 24 * 60,
            "ada",
            false,
            Happened::ReviewRequested {
                reviewer: "me".into(),
                of_me: true,
            },
        ),
        event(
            2 * 24 * 60,
            "me",
            true,
            Happened::Reviewed {
                verdict: ReviewState::Approved,
            },
        ),
        event(20, "ada", false, Happened::Pushed { commits: 2 }),
    ]));
    details
}

/// The words of the item's events drawn, top to bottom, each above the brief.
fn events_drawn(window: &Window) -> Vec<String> {
    let mut drawn: Vec<(gpui_kit::Pixels, String)> = (0..10)
        .filter_map(|n| window.try_find((gpui_kit::ElementId::from(format!("item-event-{n}")), "marker")))
        .map(|event| (event.bounds().top(), event.label().unwrap_or_default().to_owned()))
        .collect();
    let brief = window.find("brief").bounds().top();
    assert!(drawn.iter().all(|(top, _)| *top < brief), "every event above the brief");
    drawn.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    drawn.into_iter().map(|(_, words)| words).collect()
}

/// The item's events, as [`details_with_events`] tells them, in their order.
const EVENTS_SAID: [&str; 3] = ["ada requested your review", "You approved", "ada pushed 2 commits"];

#[gpui_kit::test]
fn an_items_events_lead_its_timeline_in_order_before_the_brief(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(details_with_events());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let (window, _) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        window.try_find("brief").is_some() && window.try_find(child("item-event-0", "marker")).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            inside(window, child("item-event-0", "marker"), "item-timeline"),
            "in the timeline"
        );
        assert_eq!(events_drawn(window), EVENTS_SAID);
        assert!(painted(window).contains("20m"), "each with when it happened");
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_items_events_lead_its_conversation_before_the_brief(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(details_with_events());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("brief").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| {
        painted(window).contains("Hello, world") && window.try_find(child("item-event-0", "marker")).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            inside(window, child("item-event-0", "marker"), "session-conversation"),
            "a row of the conversation"
        );
        assert_eq!(events_drawn(window), EVENTS_SAID);
        let first = (0..10)
            .find_map(|seq| window.try_find(format!("session-message-{seq}")))
            .expect("the first message is drawn");
        assert!(
            window.find("brief").bounds().bottom() <= first.bounds().top(),
            "the brief, after the events, comes before the turns"
        );
    })
    .unwrap();
}

/// In an open conversation, the brief's card being written is its first row, and the brief takes
/// its place once written (#495).
#[gpui_kit::test]
fn a_pending_brief_leads_the_conversation_until_the_brief_replaces_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    write_agents(&dir, &[]);
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    // The model holds its answer until let go.
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let (release, held) = futures::channel::oneshot::channel();
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::new(Mutex::new(Some(held))),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    // Not listed while it is sorted (#583): opened from a link.
    open_while_sorted(cx, window, &workspace);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("brief-pending").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    let first_message = |window: &Window| {
        (0..10)
            .find_map(|seq| window.try_find(format!("session-message-{seq}")))
            .expect("the first message is drawn")
            .bounds()
            .top()
    };
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            inside(window, "brief-pending", "session-conversation"),
            "the card being written is a row of the conversation"
        );
        assert!(
            window.find("brief-pending").bounds().bottom() <= first_message(window),
            "before the turns"
        );
        assert!(window.try_find("brief").is_none(), "no brief yet");
    })
    .unwrap();

    release.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("brief-pending").is_none() && window.try_find("brief").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            inside(window, "brief", "session-conversation"),
            "the brief is a row of the conversation"
        );
        assert!(
            window.find("brief").bounds().bottom() <= first_message(window),
            "before the turns"
        );
    })
    .unwrap();
}

/// With briefs on, a new item is not listed until its brief places it: the inbox says how many
/// are being sorted, and neither counts them nor says they need the user (#583).
#[gpui_kit::test]
fn a_new_item_is_listed_once_its_brief_places_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    // The model holds its answer until let go.
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let (release, held) = futures::channel::oneshot::channel();
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::new(Mutex::new(Some(held))),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    let inbox = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let inbox = workspace.read(cx).shell().unwrap().read(cx).inbox().read(cx);
            (inbox.count(), inbox.needs_me())
        })
    };
    wait_until(cx, window, |window, _| window.try_find("inbox-sorting").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let spinner = window.find("inbox-sorting");
        assert_eq!(spinner.role(), Some(Role::ProgressIndicator));
        assert_eq!(spinner.label(), Some("Being sorted by the agent: 1"));
        assert!(inside(window, "inbox-sorting", "inbox-header"), "the header's status");
        assert!(window.try_find(row_id(1)).is_none(), "not listed before its brief");
    })
    .unwrap();
    assert_eq!(inbox(cx), (0, 0), "neither counted nor told");

    release.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find("inbox-sorting").is_none()
    });
    assert_eq!(
        groups_named(cx, window, &["needs-me"])[0].3,
        [1],
        "in Needs you, where its brief put it"
    );
    assert_eq!(inbox(cx), (1, 1));
}

/// Many new notifications at once while the agent sorts (#798): listed before their items are
/// read, then read, then briefed. Needs you's count never goes down but for the one item no
/// longer notified, which leaves at once: nothing is listed to vanish seconds later.
#[gpui_kit::test]
fn needs_you_never_counts_down_while_new_notifications_are_read_and_sorted(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let held_brief = Arc::new(Mutex::new(None));
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::clone(&held_brief),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    let needs_you = |cx: &mut TestAppContext| {
        cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).inbox().read(cx).needs_me())
    };
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(1)).is_some() && window.try_find(row_id(3)).is_some()
    });
    assert_eq!(needs_you(cx), 2);

    // Every count the inbox takes from now on.
    let counts = Rc::new(RefCell::new(vec![2]));
    let _counting = cx.update(|cx| {
        let inbox = workspace.read(cx).shell().unwrap().read(cx).inbox().clone();
        let counts = Rc::clone(&counts);
        cx.observe(&inbox, move |inbox, cx| {
            let count = inbox.read(cx).needs_me();
            let mut counts = counts.borrow_mut();
            if counts.last() != Some(&count) {
                counts.push(count);
            }
        })
    });

    // The next read lists item 1 again, four new items and no longer item 3, holds, then reads
    // the new items; the first of their briefs holds too.
    let new = [4, 5, 6, 7];
    let notified = |number| {
        let mut listed = entry(number, Reason::ReviewRequested);
        listed.item.state = ItemState::Unknown;
        listed.item.author = None;
        listed.keep_stored_item = true;
        listed
    };
    *fake.listed.lock().unwrap() = Some([1].into_iter().chain(new).map(notified).collect());
    *fake.entries.lock().unwrap() = [1]
        .into_iter()
        .chain(new)
        .map(|number| entry(number, Reason::ReviewRequested))
        .collect();
    let (release_read, read) = futures::channel::oneshot::channel();
    *fake.held.lock().unwrap() = Some(read);
    let (release_brief, brief) = futures::channel::oneshot::channel();
    *held_brief.lock().unwrap() = Some(brief);
    engine(cx, &workspace).sync_now();

    // Listed, not read yet.
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_none());
    assert_eq!(
        needs_you(cx),
        1,
        "item 3 left; the new ones are not counted before their briefs"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("inbox-sorting").label(),
            Some("Being sorted by the agent: 4"),
            "they are being sorted"
        );
    })
    .unwrap();
    release_read.send(()).unwrap();
    // Read, their briefs are being written: the first one held.
    wait_until(cx, window, |window, _| {
        window.try_find(row_id(4)).is_some() || window.try_find(row_id(7)).is_some()
    });
    release_brief.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("inbox-sorting").is_none()
            && new.iter().all(|&number| window.try_find(row_id(number)).is_some())
    });

    assert_eq!(needs_you(cx), 5);
    assert_eq!(counts.borrow()[..2], [2, 1], "item 3 leaves first, alone");
    let after = counts.borrow()[1..].to_vec();
    assert!(
        after.windows(2).all(|pair| pair[0] < pair[1]),
        "then only goes up: {after:?}"
    );
}

/// An item open in its tab moves to the group its next brief says, even into a folded one: no
/// pinning (#583).
#[gpui_kit::test]
fn an_open_item_moves_where_its_next_brief_puts_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let (window, workspace) = open_with_brief(cx, &dir, &fake);
    assert_eq!(groups_named(cx, window, &["needs-me"])[0].3, [1]);
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(row_id(1)).selected(), Some(true));
    })
    .unwrap();

    // Its details change: its next brief says nothing is left for the user.
    let mut changed = asked_details();
    changed.push(Section::Description("Change 2 lands first; this one waits.".into()));
    *fake.details.lock().unwrap() = Some(changed);
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.refresh_details(key(1))).unwrap();
    // Its row moves in the frame its tab shows the brief: a round applies both of one state of
    // the store (#675).
    let mut groups = Vec::new();
    wait_until(cx, window, |window, _| {
        groups = groups_in(window, &["needs-me", "dismissed"]);
        window.find("brief").label() == Some("Waits on the 1.3 pipeline; nothing for you yet")
    });
    assert_eq!(
        (groups[0].2.as_str(), groups[1].2.as_str(), groups[1].1),
        ("0", "1", false),
        "moved to Dismissed, folded"
    );
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find(row_id(1)).is_none(),
            "its row folded away with its group"
        );
    })
    .unwrap();
}

/// What the inbox's row of item 1 and its tab say of its brief: its line and its group, each
/// `None` when it shows none; `None` when either is not shown.
fn briefs_shown(bridge: &gpui_kit::Entity<gargouille::state::Bridge>, cx: &App) -> Option<(BriefShown, BriefShown)> {
    let bridge = bridge.read(cx);
    let row = bridge.inbox().read(cx).rows().iter().find(|row| row.key == key(1))?;
    let model = bridge.item_model(&key(1))?;
    let view = model.read(cx).view()?;
    let tab = view.row.brief.as_ref();
    Some((
        (row.brief.as_ref().map(ToString::to_string), row.group),
        (
            tab.and_then(|brief| brief.written.as_ref())
                .map(|written| written.title.clone()),
            tab.and_then(|brief| brief.group),
        ),
    ))
}

/// A brief as a row or a tab shows it: its line, its group.
type BriefShown = (Option<String>, Option<gargouille_engine::BriefGroup>);

/// A brief stored while a round reads is applied to the inbox and to the item's tab in the same
/// round: a round reads them from one state of the store, so they never show different briefs
/// (#675).
#[gpui_kit::test]
fn an_open_item_and_its_row_never_show_different_briefs(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let held_brief = Arc::new(Mutex::new(None));
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::clone(&held_brief),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| {
        window
            .try_find("brief")
            .and_then(|brief| brief.label().map(str::to_owned))
            .as_deref()
            == Some("Checks failed on a renamed task")
    });
    let engine = engine(cx, &workspace);
    let bridge = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).bridge().clone());

    // Every state applied is checked, whatever round applied it.
    let disagreed: Rc<RefCell<Vec<(BriefShown, BriefShown)>>> = Rc::default();
    let check = {
        let (bridge, disagreed) = (bridge.clone(), Rc::clone(&disagreed));
        move |cx: &mut App| {
            if let Some((row, tab)) = briefs_shown(&bridge, cx)
                && row != tab
            {
                disagreed.borrow_mut().push((row, tab));
            }
        }
    };
    let _observed = cx.update(|cx| {
        let inbox = bridge.read(cx).inbox().clone();
        let model = bridge.read(cx).item_model(&key(1)).expect("item 1 is open");
        let on_inbox = check.clone();
        let on_model = check.clone();
        [
            cx.observe(&inbox, move |_, cx| on_inbox(cx)),
            cx.observe(&model, move |_, cx| on_model(cx)),
        ]
    });

    // Its details change; its next brief, saying nothing is left for the user, is held.
    let (release, held) = futures::channel::oneshot::channel();
    *held_brief.lock().unwrap() = Some(held);
    let mut changed = asked_details();
    changed.push(Section::Description("Change 2 lands first; this one waits.".into()));
    *fake.details.lock().unwrap() = Some(changed);
    futures::executor::block_on(engine.refresh_details(key(1))).unwrap();
    wait_until(cx, window, |_, _| held_brief.lock().unwrap().is_none());
    cx.run_until_parked();

    // A round starts, reading what a change of the item touches: the inbox and its tab.
    futures::executor::block_on(engine.set_care(key(1), None)).unwrap();
    cx.run_until_parked();
    // The brief is stored while that round reads.
    release.send(()).unwrap();
    let handled = || {
        futures::executor::block_on(engine.item(key(1)))
            .unwrap()
            .and_then(|view| view.row.brief)
            .and_then(|brief| brief.group)
            == Some(gargouille_engine::BriefGroup::Handled)
    };
    for _ in 0..500 {
        if handled() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(handled(), "the next brief was stored");
    wait_until(cx, window, |window, cx| {
        window.find("brief").label() == Some("Waits on the 1.3 pipeline; nothing for you yet")
            && briefs_shown(&bridge, cx).is_some_and(|(row, tab)| row == tab)
    });
    cx.update(|cx| check(cx));
    assert_eq!(*disagreed.borrow(), [], "the row and the tab showed different briefs");
}

/// Items 1 to 4, sorted by the agent: change 2's brief says it is handled.
fn open_sorted(cx: &mut TestAppContext, dir: &TempDir, fake: &Arc<Fake>) -> AnyWindowHandle {
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Mention),
        entry(3, Reason::Subscribed),
        entry(4, Reason::Author),
    ];
    let window = open(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    groups_when(cx, window, &["dismissed"], |groups| groups[0].2 == "2");
    window
}

#[gpui_kit::test]
fn with_briefs_the_inbox_is_sorted_by_the_agent(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_sorted(cx, &dir, &fake);
    let names = ["needs-me", "later", "dismissed", "done"];
    // What needs you open; what is for your information and what was dismissed folded.
    assert_eq!(
        groups_named(cx, window, &names),
        [
            ("Needs you".to_owned(), true, "1".to_owned(), vec![1]),
            ("For your information".to_owned(), false, "1".to_owned(), vec![]),
            ("Dismissed".to_owned(), false, "2".to_owned(), vec![]),
            ("Done".to_owned(), false, "0".to_owned(), vec![]),
        ]
    );
    cx.update_window(window, |_, window, _| {
        let tops: Vec<_> = names
            .iter()
            .map(|name| {
                window
                    .find(child_of(&format!("inbox-group-{name}"), "header"))
                    .bounds()
                    .top()
            })
            .collect();
        assert!(tops.is_sorted(), "in this order, top to bottom: {tops:?}");
    })
    .unwrap();
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            said_label(window, child("inbox-header", "count")).as_deref(),
            Some("1"),
            "the place counts what needs you alone"
        );
    })
    .unwrap();
    toggle_group(cx, window, "dismissed");
    toggle_group(cx, window, "later");
    let sorted = groups_named(cx, window, &names);
    assert_eq!(sorted[2].3, [3, 2], "the brief's say, and what the rules ruled out");
    assert_eq!(sorted[1].3, [4]);
    cx.update_window(window, |_, window, _| {
        assert!(
            written_by(window, "inbox-group-dismissed-rules").is_none(),
            "no \"rules: N\""
        );
        let info = window.find(RULES_INFO);
        assert_eq!(info.role(), Some(Role::Button), "an info icon the keyboard reaches");
        assert_eq!(
            info.label(),
            Some(
                "1 of these was ruled out automatically by Gargouille's rules (subscribed threads, bots, \
                 closed items), no model asked"
            ),
            "how many the rules put there, and why"
        );
        assert_eq!(
            written_by(window, (row_id(2), "brief")).as_deref(),
            Some("· Waits on the 1.3 pipeline; nothing for you yet")
        );
    })
    .unwrap();
}

/// The (i) on Dismissed, saying what the rules put there.
const RULES_INFO: &str = "inbox-group-dismissed-rules-info";

/// The (i) on Dismissed sits right after its count (#480): Tab or a click reaches it and shows
/// its text, Escape hides it, and neither its keys nor a click fold the group; a row clicked
/// still focuses the list.
#[gpui_kit::test]
fn the_rules_info_tip_follows_the_count_and_the_keyboard_reads_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_sorted(cx, &dir, &fake);
    let tip = format!("{RULES_INFO}-tip");
    let header = child_of("inbox-group-dismissed", "header");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let info = window.find(RULES_INFO).bounds();
        let count = window.find(child_of("inbox-group-dismissed", "count")).bounds();
        let band = window.find(child_of("inbox-group-dismissed", "band")).bounds();
        assert!(count.right() <= info.left(), "right after the group's count");
        assert!(info.right() < band.center().x, "beside it, not at the title's far end");
        assert!(window.try_find(tip.clone()).is_none(), "no text at rest");
    })
    .unwrap();
    let focused = |cx: &mut TestAppContext, id: gpui_kit::ElementId| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).focused() == Some(true)
        })
        .unwrap()
    };
    let tip_shown = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(tip.clone()).is_some()
                && painted(window).contains("ruled out automatically by Gargouille's rules")
        })
        .unwrap()
    };
    let open = |cx: &mut TestAppContext| groups_named(cx, window, &["dismissed"])[0].1;
    assert!(!open(cx), "Dismissed starts folded");

    // The keyboard: the group's title, then the (i), which shows its text.
    let mut stops = 0;
    while !focused(cx, header.clone()) {
        stops += 1;
        assert!(stops < 30, "Tab reaches the group's title");
        cx.simulate_keystrokes(window, "tab");
    }
    assert!(!tip_shown(cx), "no text before the (i) has the focus");
    cx.simulate_keystrokes(window, "tab");
    assert!(focused(cx, RULES_INFO.into()), "Tab reaches the (i) next");
    assert!(tip_shown(cx), "the keyboard sees its text");
    cx.simulate_keystrokes(window, "enter space");
    assert!(!open(cx), "Enter and Space on it leave the group folded");
    cx.simulate_keystrokes(window, "escape");
    assert!(!tip_shown(cx), "Escape hides its text");
    assert!(focused(cx, RULES_INFO.into()), "and keeps the focus");

    // A row clicked gives the focus to the list and hides the text.
    click(cx, window, row_id(1));
    assert!(focused(cx, "inbox-rows".into()), "a click on a row focuses the list");
    assert!(!focused(cx, RULES_INFO.into()), "and takes the focus from the (i)");
    assert!(!tip_shown(cx), "which shows no text then");

    // A click on the (i) in the list keeps the focus there and shows its text (#678), and
    // leaves the group as it was.
    click(cx, window, RULES_INFO);
    assert!(
        focused(cx, RULES_INFO.into()),
        "a click on the (i) gives it the focus, kept"
    );
    assert!(tip_shown(cx), "and shows its text");
    assert!(!open(cx), "a click on it leaves the group folded");

    // A row clicked still focuses the list.
    click(cx, window, row_id(1));
    assert!(focused(cx, "inbox-rows".into()), "a row still focuses the list");
    assert!(!focused(cx, RULES_INFO.into()), "rather than the (i)");
    assert!(!tip_shown(cx), "and the text goes");
}

/// Once Dismissed holds more than a page, its (i) and "Show more" both show, in that order: the
/// (i) right after the count, "Show more" after it, and Tab goes from the one to the other.
#[gpui_kit::test]
fn the_rules_info_tip_and_show_more_both_show(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    let ruled_out = u64::try_from(gargouille::pages::inbox::PAGE).unwrap() + 3;
    let mut entries = vec![entry(1, Reason::ReviewRequested)];
    entries.extend((100..100 + ruled_out).map(|number| entry(number, Reason::Subscribed)));
    *fake.entries.lock().unwrap() = entries;
    let window = open(cx, setup(&dir, &fake, SOURCES));
    let count = ruled_out.to_string();
    wait_until(cx, window, |window, _| {
        window.try_find(child_of("inbox-group-dismissed", "header")).is_some()
    });
    groups_when(cx, window, &["dismissed"], |groups| groups[0].2 == count);
    toggle_group(cx, window, "dismissed");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("inbox-group-dismissed-more").is_some(),
            "more than a page"
        );
        assert_eq!(
            window.find(RULES_INFO).label(),
            Some(
                format!(
                    "{ruled_out} of these were ruled out automatically by Gargouille's rules \
                     (subscribed threads, bots, closed items), no model asked"
                )
                .as_str()
            ),
            "the (i) stays"
        );
        let info = window.find(RULES_INFO).bounds();
        let more = window.find("inbox-group-dismissed-more").bounds();
        assert!(info.right() < more.left(), "the (i) before \"Show more\"");
    })
    .unwrap();
    // The (i) has the focus a click gives it; the next Tab stop is "Show more".
    click(cx, window, RULES_INFO);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(RULES_INFO).focused(), Some(true), "the (i) has the focus");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "tab");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("inbox-group-dismissed-more").focused(),
            Some(true),
            "Tab goes from the (i) to \"Show more\""
        );
    })
    .unwrap();
}

/// Sorted by the agent, a row's menu moves it to the groups by their names: Needs you and For
/// your information.
#[gpui_kit::test]
fn sorted_by_the_agent_the_row_menu_names_the_agents_groups(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_sorted(cx, &dir, &fake);
    toggle_group(cx, window, "later");
    let menu_of = |cx: &mut TestAppContext, number: u64| {
        // The last menu closed first: it may lie over the row.
        cx.update_window(window, |_, window, cx| window.press("escape", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(row_id(number), cx);
        })
        .unwrap();
        wait_until(cx, window, |window, _| {
            open_menu(window).iter().any(|item| item == "Mark done")
        });
        cx.update_window(window, |_, window, _| open_menu(window)).unwrap()
    };
    assert_eq!(
        menu_of(cx, 1),
        [
            "Open",
            "Open in the browser",
            "Copy link",
            "Move to For your information",
            "Mark done"
        ]
    );
    assert_eq!(
        menu_of(cx, 4),
        [
            "Open",
            "Open in the browser",
            "Copy link",
            "Move to Needs you",
            "Mark done"
        ]
    );
}

#[gpui_kit::test]
fn sorted_by_the_agent_an_item_is_in_the_same_group_wherever_it_is_shown(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Mention),
        entry(3, Reason::Subscribed),
        entry(4, Reason::Author),
    ];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let live = cx.update(|cx| {
        let shell = workspace.read(cx).shell().expect("the engine runs").read(cx);
        std::rc::Rc::clone(shell.bridge().read(cx).live())
    });
    // Where a live item's menu, a linked item's and a view's row say it is.
    wait_until(cx, window, |_, _| {
        live.place(&key(2)).map(|(group, _)| group) == Some(gargouille::state::Group::Dismissed)
    });
    assert_eq!(
        live.place(&key(3)).map(|(group, _)| group),
        Some(gargouille::state::Group::Dismissed),
        "ruled out by the rules: dismissed"
    );
}

#[gpui_kit::test]
fn a_move_by_hand_wins_over_the_brief(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let window = open_sorted(cx, &dir, &fake);
    toggle_group(cx, window, "dismissed");
    click(cx, window, row_id(2));
    tab_to(cx, window, &"inbox-rows".into());
    cx.simulate_keystrokes(window, "n");
    let names = ["needs-me", "later", "dismissed", "done"];
    groups_when(cx, window, &names, |groups| groups[0].3 == [2, 1]);
}

/// While the model writes an item's brief, its row says so with a quiet marker and its page shows
/// the brief's card being written; then the brief (#495).
#[gpui_kit::test]
fn an_item_being_briefed_says_so_in_its_row_and_on_its_page(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    std::fs::write(dir.0.join("providers.toml"), BRIEF_PROVIDERS).unwrap();
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(asked_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, SOURCES)).ok().unwrap();
    let held_brief = Arc::new(Mutex::new(None));
    let (release, held) = futures::channel::oneshot::channel();
    *held_brief.lock().unwrap() = Some(held);
    setup.llm = Arc::new(FakeLlm {
        held_brief: Arc::clone(&held_brief),
        ..FakeLlm::default()
    });
    let (window, workspace) = open_workspace(cx, Arc::new(setup));

    // Its first brief: not listed while it is sorted (#583); its page, opened from a link, shows
    // the brief's card being written.
    open_while_sorted(cx, window, &workspace);
    wait_until(cx, window, |window, _| window.try_find("brief-pending").is_some());
    cx.update_window(window, |_, window, _| {
        let pending = window.find("brief-pending");
        assert_eq!(pending.role(), Some(Role::Status));
        assert_eq!(pending.label(), Some("Writing the brief…"));
        assert!(inside(window, "brief-pending", "item-timeline"), "where the brief goes");
        assert!(window.try_find("brief").is_none(), "no brief yet");
    })
    .unwrap();
    release.send(()).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("brief-pending").is_none()
            && window.try_find("brief").is_some()
            && window.try_find(row_id(1)).is_some()
            && window.try_find("status-briefs").is_none()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("brief").label(), Some("Checks failed on a renamed task"));
    })
    .unwrap();

    // Listed, its brief written again (its details changed): its row says so, its brief stays.
    let (release, held) = futures::channel::oneshot::channel();
    *held_brief.lock().unwrap() = Some(held);
    let mut changed = asked_details();
    changed.push(Section::Description("The lint job calls a renamed task.".into()));
    *fake.details.lock().unwrap() = Some(changed);
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.refresh_details(key(1))).unwrap();
    let marker = (row_id(1), "pending");
    wait_until(cx, window, |window, _| {
        window
            .try_find(marker.clone())
            .is_some_and(|marker| marker.label() == Some("Writing the brief"))
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("brief").is_some(), "the brief stays shown (#581)");
        assert!(window.try_find("brief-pending").is_none());
    })
    .unwrap();
    release.send(()).unwrap();
    wait_until(cx, window, |window, _| window.try_find(marker.clone()).is_none());
}

/// Opens item 1, not listed while the agent sorts it (#583), by its key, as a link does.
fn open_while_sorted(cx: &mut TestAppContext, window: AnyWindowHandle, workspace: &gpui_kit::Entity<Workspace>) {
    wait_until(cx, window, |window, _| window.try_find("inbox-sorting").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find(row_id(1)).is_none(), "not listed while it is sorted");
    })
    .unwrap();
    let shell = cx.update(|cx| workspace.read(cx).shell().expect("the engine started").clone());
    cx.update_window(window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.open_item(key(1), window, cx));
    })
    .unwrap();
}
