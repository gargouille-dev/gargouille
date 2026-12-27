//! A stack of changes in a session: one row in the margin's list, what it holds under it, offered
//! as one (#1134).

use std::sync::Arc;

use gargouille::Workspace;
use gargouille_model::agent::SessionKey;
use gargouille_model::{Item, ItemKey, ItemState, ItemType, Reason};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

use crate::support::{
    Fake, SOURCES, TempDir, child, engine, entry, key, link_id, open_workspace, painted, row_id, setup, tab_to,
    wait_until, write_agents,
};

/// Stack 56, holding changes 2 (merged), 3 (its checks fail) and 4.
fn stack_key() -> ItemKey {
    ItemKey::stack("fake", "example.com", "acme/widget", 56)
}

fn stack_of_three() -> gargouille_model::Stack {
    use gargouille_model::StackedChecks::{Failed, Passed};

    let change = |number, state, checks| gargouille_model::StackedChange {
        key: key(number),
        title: format!("Change {number}"),
        state,
        checks,
    };
    gargouille_model::Stack {
        base: "main".into(),
        open: true,
        changes: vec![
            change(2, ItemState::Merged, None),
            change(3, ItemState::Open, Some(Failed)),
            change(4, ItemState::Open, Some(Passed)),
        ],
    }
}

/// The row of change `number` in what a stack holds.
fn stacked_row(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::from((
        child("item-stack", "changes"),
        gpui_kit::SharedString::from(key(number).to_string()),
    ))
}

/// The session about #1 in front, #2 then stack 56 linked to it, the stack read.
fn session_with_a_stack(
    cx: &mut TestAppContext,
) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>, SessionKey) {
    let (dir, window, workspace, session) = session_beside_a_stack(cx);
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.link_items(session, vec![key(2), stack_key()])).unwrap();
    // Asked for once it is drawn: read when the asks settle.
    wait_until(cx, window, |window, _| window.try_find(link_id(&stack_key())).is_some());
    cx.executor().advance_clock(gargouille::state::QUIET);
    wait_until(cx, window, |window, _| {
        window
            .try_find(link_id(&stack_key()))
            .is_some_and(|row| row.label() == Some("acme/widget#56, Stack · 1 of 3 merged"))
            && window.try_find(link_id(&key(2))).is_none()
    });
    (dir, window, workspace, session)
}

/// The session about #1 in front, nothing linked to it; stack 56 is at the source.
fn session_beside_a_stack(
    cx: &mut TestAppContext,
) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>, SessionKey) {
    session_reading(cx, &Arc::new(Fake::default()))
}

/// The same, on `fake`.
fn session_reading(
    cx: &mut TestAppContext,
    fake: &Arc<Fake>,
) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>, SessionKey) {
    let dir = TempDir::new();
    *fake.entries.lock().unwrap() = (1..=4).map(|number| entry(number, Reason::Author)).collect();
    *fake.stack.lock().unwrap() = Some(stack_of_three());
    *fake.found.lock().unwrap() = vec![Item {
        key: stack_key(),
        item_type: ItemType::Stack,
        title: "Stack of 3 pull requests".into(),
        url: "https://example.com/acme/widget/stack/56".into(),
        author: None,
        stack: Some(gargouille_model::StackProgress { changes: 3, merged: 1 }),
        ..entry(1, Reason::Author).item
    }];
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(4)).is_some());
    let options = gargouille_model::agent::StartOptions {
        about: Some(gargouille_model::agent::SessionAbout::Item(key(1))),
        ..Default::default()
    };
    let engine = engine(cx, &workspace);
    let session = futures::executor::block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.sessions().read(cx).list().read(cx).summary(session).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    (dir, window, workspace, session)
}

/// A stack linked is one row, whatever it holds; what it holds shows under the list, one of its
/// changes in its place, the list and the session as they were.
#[gpui_kit::test]
fn a_linked_stack_is_one_row_and_its_changes_show_under_the_list(cx: &mut TestAppContext) {
    let (_dir, window, workspace, _) = session_with_a_stack(cx);
    let tabs =
        |cx: &mut TestAppContext| cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).open_tabs().tabs.len());
    let before = tabs(cx);
    let click = |cx: &mut TestAppContext, id: gpui_kit::ElementId| {
        cx.update_window(window, |_, window, cx| window.click(id, cx)).unwrap();
    };
    let strip = |part: &'static str| child("stack-strip", part);

    click(cx, link_id(&stack_key()));
    wait_until(cx, window, |window, _| window.try_find(stacked_row(4)).is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(link_id(&stack_key())).selected(), Some(true));
        assert_eq!(
            window.find(stacked_row(3)).label(),
            Some("2, #3, Open, checks failing, Change 3")
        );
        assert!(painted(window).contains("into main · 1 merged · 1 failing"));
        assert!(window.try_find("stack-strip").is_none(), "over a change only");
    })
    .unwrap();

    // From the keyboard too: its changes are a tab stop.
    tab_to(cx, window, &child("item-stack", "changes"));

    // One of its changes: in the stack's place, its row still the one chosen.
    click(cx, stacked_row(3));
    wait_until(cx, window, |window, _| {
        window.try_find(strip("place")).is_some() && window.try_find("item-stack").is_none()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(link_id(&stack_key())).selected(), Some(true));
        assert!(window.try_find(link_id(&key(3))).is_none(), "no row of its own");
        assert_eq!(
            window.find(strip("place")).label(),
            Some("Pull requests of the stack: 2 of 3")
        );
        assert_eq!(
            window.find(strip("place")).focused(),
            Some(true),
            "the keys go on from there"
        );
        assert!(
            window
                .find("item-header")
                .label()
                .is_some_and(|label| label.contains("Change 3"))
        );
    })
    .unwrap();

    // The next one, then the stack again.
    click(cx, strip("next"));
    wait_until(cx, window, |window, _| {
        window.find(strip("place")).label() == Some("Pull requests of the stack: 3 of 3")
    });
    click(cx, strip("place"));
    let whole = gpui_kit::ElementId::from((strip("changes"), "whole"));
    wait_until(cx, window, |window, _| window.try_find(whole.clone()).is_some());
    click(cx, whole);
    wait_until(cx, window, |window, _| {
        window.try_find("item-stack").is_some() && window.try_find("stack-strip").is_none()
    });
    assert_eq!(tabs(cx), before, "all in the session's tab");
}

/// Named in the conversation, a change whose stack is linked shows under the stack's row, not in
/// a tab of its own.
#[gpui_kit::test]
fn a_change_of_a_linked_stack_shows_beside_the_conversation_that_names_it(cx: &mut TestAppContext) {
    let (_dir, window, workspace, _) = session_with_a_stack(cx);
    let tabs =
        |cx: &mut TestAppContext| cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).open_tabs().tabs.len());
    let before = tabs(cx);

    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.show_item(key(4), window, cx));
    })
    .unwrap();

    wait_until(cx, window, |window, _| {
        window
            .try_find(child("stack-strip", "place"))
            .is_some_and(|place| place.label() == Some("Pull requests of the stack: 3 of 3"))
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(link_id(&stack_key())).selected(), Some(true));
    })
    .unwrap();
    assert_eq!(tabs(cx), before);
}

/// Named at the end of a turn with the changes it holds, a stack is offered alone, saying what it
/// is.
#[gpui_kit::test]
fn a_stack_the_agent_names_is_offered_as_one(cx: &mut TestAppContext) {
    let (_dir, window, workspace, session) = session_beside_a_stack(cx);
    let engine = engine(cx, &workspace);
    let said = "/echo https://example.com/acme/widget/stack/56 holds \
                https://example.com/acme/widget/pull/3 and https://example.com/acme/widget/pull/4";
    futures::executor::block_on(engine.prompt_text(session, said.into())).unwrap();

    wait_until(cx, window, |window, _| window.try_find(link_id(&stack_key())).is_some());
    cx.executor().advance_clock(gargouille::state::QUIET);
    wait_until(cx, window, |window, _| {
        window
            .try_find(link_id(&stack_key()))
            .is_some_and(|row| row.label() == Some("acme/widget#56, suggested, Stack of 3 pull requests"))
            && window.try_find(link_id(&key(3))).is_none()
            && window.try_find(link_id(&key(4))).is_none()
    });
}

/// Written as the agent is told to, a number: its chip, and its card, say as much as a link's.
#[gpui_kit::test]
fn a_stack_named_by_its_number_says_how_far_it_is(cx: &mut TestAppContext) {
    let (_dir, window, workspace, session) = session_beside_a_stack(cx);
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.prompt_text(session, "/echo Stack #56 is up.".into())).unwrap();

    let mut said = None;
    for _ in 0..3 {
        wait_until(cx, window, |window, _| painted(window).contains("is up."));
        cx.executor().advance_clock(gargouille::state::QUIET);
    }
    wait_until(cx, window, |_, cx| {
        let stack = gargouille_ui::live::snapshot(&stack_key(), cx);
        said = stack.and_then(|stack| Some((stack.words?, stack.detail?, stack.progress?.label)));
        said.is_some()
    });
    let (words, detail, progress) = said.unwrap();
    assert_eq!(words, "(stack of 3)");
    assert_eq!(detail, "into main · 1 merged · 1 failing");
    assert_eq!(progress, "1 of 3 merged, 1 passing, 1 failing");
}

/// A change that left a stack read before: its own details say it is in none, so no strip leads to
/// the others, unless the stack is linked, whose row then shows it.
#[gpui_kit::test]
fn a_change_that_left_its_stack_has_no_strip(cx: &mut TestAppContext) {
    let fake = Arc::new(Fake::default());
    fake.unstacked.store(true, std::sync::atomic::Ordering::SeqCst);
    let (_dir, window, workspace, _) = session_reading(cx, &fake);
    // Read, as a chip of it has it read.
    cx.update(|cx| assert!(gargouille_ui::live::snapshot(&stack_key(), cx).is_none()));
    cx.run_until_parked();
    cx.executor().advance_clock(gargouille::state::QUIET);
    wait_until(cx, window, |_, cx| {
        gargouille_ui::live::snapshot(&stack_key(), cx).is_some_and(|stack| stack.progress.is_some())
    });

    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_item(key(3), window, cx));
    })
    .unwrap();

    wait_until(cx, window, |window, _| {
        painted(window).contains("main") && window.try_find("item-header").is_some()
    });
    wait_until(cx, window, |window, _| window.try_find("stack-strip").is_none());
}
