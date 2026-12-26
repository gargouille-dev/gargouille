//! Several items chosen at once (#557): the bar, the session they start.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gargouille::Workspace;
use gargouille_model::agent::SessionKey;
use gargouille_model::{Care, ItemKey, ItemState, Reason};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};

use crate::support::{
    Fake, SECONDARY, SOURCES, TempDir, child_of, chip_of, chosen_in_inbox, click, click_labelled, click_with,
    close_settings, draft_text, draft_with_chosen, engine, engine_of, entry, field_focused, in_margin, inbox_of_three,
    key, link_row, linked_details, links_of, numbers, open_pull_request_tab, open_views, open_views_after,
    open_workspace, painted, palette_find, palette_rows, press, row_id, said_label, secondary_key, send, send_draft,
    send_from_start, session_model, settings_row, setup, shown_menu, tab_to, tabs, user_messages, view_entry, view_row,
    views_fake, wait_until, wait_with_clock, write_agents, write_first_message, write_in,
};

#[gpui_kit::test]
fn inbox_rows_are_chosen_with_ctrl_shift_and_the_keys_and_the_bar_shows_while_two_are(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = inbox_of_three(cx);
    let toggle = secondary_key(cx);
    click(cx, window, row_id(3));
    assert_eq!(tabs(cx, window), [("acme/widget#3".to_owned(), true)]);
    click_with(cx, window, row_id(1), toggle);
    assert_eq!(
        chosen_in_inbox(cx, &workspace),
        [3, 1],
        "the open row, and the one toggled"
    );
    assert_eq!(
        tabs(cx, window),
        [("acme/widget#3".to_owned(), true)],
        "nothing more opens"
    );
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(row_id(1)).selected(), Some(true));
        assert_eq!(window.find(row_id(2)).selected(), Some(false));
        assert_eq!(
            said_label(window, "inbox-selection")
                .as_deref()
                .map(|said| said.contains("2 selected")),
            Some(true)
        );
        assert_eq!(
            window.find("inbox-selection-start").label(),
            Some("Start a session with 2 items")
        );
    })
    .unwrap();

    // A plain click opens one row and clears them; Shift+click chooses a range from it.
    click(cx, window, row_id(3));
    assert_eq!(chosen_in_inbox(cx, &workspace), Vec::<u64>::new());
    click_with(cx, window, row_id(1), gpui_kit::Modifiers::shift());
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2, 1]);
    // Escape clears it, from the list: the bar goes.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(chosen_in_inbox(cx, &workspace), Vec::<u64>::new());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inbox-selection").is_none(), "no bar");
    })
    .unwrap();
    // The keys: Shift+Down extends from the row open.
    click(cx, window, row_id(3));
    cx.update_window(window, |_, window, cx| {
        window.press("shift-down", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2]);

    // The inbox changing keeps them chosen, by item.
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let inbox = shell.inbox().clone();
        inbox.update(cx, |inbox, cx| {
            inbox.set_open(gargouille::state::Group::NeedsMe, false, cx);
        });
        inbox.update(cx, |inbox, cx| {
            inbox.set_open(gargouille::state::Group::NeedsMe, true, cx);
        });
    });
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2]);
}

#[gpui_kit::test]
fn the_bar_marks_the_rows_chosen_done_and_a_chosen_rows_menu_moves_them_all(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = inbox_of_three(cx);
    let toggle = secondary_key(cx);
    click(cx, window, row_id(3));
    click_with(cx, window, row_id(2), toggle);
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2]);

    // A chosen row's menu acts on them all.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.right_click(row_id(2), cx);
    })
    .unwrap();
    click_labelled(cx, window, "Move to Later");
    let care = |cx: &mut TestAppContext, n: u64| {
        cx.update(|cx| {
            let shell = workspace.read(cx).shell().unwrap().read(cx);
            let inbox = shell.inbox().read(cx).live_query().read(cx);
            inbox
                .rows()
                .iter()
                .find(|row| row.key == key(n))
                .map(|row| (row.care, row.done))
        })
    };
    for _ in 0..200 {
        if care(cx, 3) == Some((Care::Later, false)) && care(cx, 2) == Some((Care::Later, false)) {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(care(cx, 3), Some((Care::Later, false)));
    assert_eq!(care(cx, 2), Some((Care::Later, false)));
    assert_eq!(care(cx, 1), Some((Care::NeedsMe, false)), "not chosen: stays");
    assert_eq!(
        chosen_in_inbox(cx, &workspace),
        Vec::<u64>::new(),
        "moved: the selection ends"
    );

    // Chosen again, then Done for them all from the bar.
    click(cx, window, row_id(1));
    click_with(cx, window, row_id(3), toggle);
    assert_eq!(chosen_in_inbox(cx, &workspace), [1, 3]);
    click(cx, window, "inbox-selection-done");
    for _ in 0..200 {
        if care(cx, 1).is_some_and(|(_, done)| done) && care(cx, 3).is_some_and(|(_, done)| done) {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(care(cx, 1).unwrap().1 && care(cx, 3).unwrap().1, "both done");
    assert!(!care(cx, 2).unwrap().1, "not chosen: not done");
    assert_eq!(chosen_in_inbox(cx, &workspace), Vec::<u64>::new());
}

/// An item a session covers without being about it leads to that session, from the inbox as
/// from the palette: no tab of its own, no start; its session's tab, the item chosen in its
/// margin, the only row the inbox selects; the palette hands the keys to its composer (#947).
#[gpui_kit::test]
fn three_items_chosen_start_one_session_linked_to_them_all_and_each_leads_to_it(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = inbox_of_three(cx);
    let session = start_with_chosen(cx, window, &workspace, &[3, 2, 1]);

    // Linked to them all, by the user; about none of them.
    let linked = links_of(cx, &workspace, session);
    assert_eq!(
        linked,
        [3, 2, 1]
            .map(|n| (key(n), gargouille_model::agent::LinkState::Linked))
            .to_vec(),
        "in the list's order"
    );
    // Its margin lists them.
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| in_margin(window, &gpui_kit::ElementId::Name(link_row(n).into())))
    });
    let tabs_before = tabs(cx, window).len();

    // What the session's tab shows: the session, the rows chosen in its margin and in the inbox.
    let shown = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let active = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("start-composer").is_none(), "no start of its own");
            let chosen = |id: String| {
                window
                    .try_find(gpui_kit::ElementId::Name(id.into()))
                    .and_then(|row| row.selected())
                    == Some(true)
            };
            let margin: Vec<u64> = (1..=3).filter(|&n| chosen(link_row(n))).collect();
            let inbox: Vec<u64> = (1..=3)
                .filter(|&n| window.try_find(row_id(n)).and_then(|row| row.selected()) == Some(true))
                .collect();
            (active, margin, inbox)
        })
        .unwrap()
    };

    // Item 2 from the inbox: its session, item 2 chosen there; the inbox selects it alone.
    click(cx, window, "place-inbox");
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
    click(cx, window, row_id(2));
    assert_eq!(shown(cx), (Some(session), vec![2], vec![2]));
    assert_eq!(tabs(cx, window).len(), tabs_before, "no tab of its own");

    // Item 3, the same tab: the choice and the inbox's selection move.
    click(cx, window, row_id(3));
    assert_eq!(shown(cx), (Some(session), vec![3], vec![3]));

    // Item 1 from the palette: the same, its keys in the session's composer.
    palette_find(cx, window, "acme/widget#1");
    wait_until(cx, window, |window, _| !palette_rows(window, "items").is_empty());
    cx.simulate_keystrokes(window, "enter");
    assert_eq!(shown(cx), (Some(session), vec![1], vec![1]));
    assert_eq!(tabs(cx, window).len(), tabs_before, "no tab of its own");
    assert!(
        field_focused(cx, window, "session-composer"),
        "the keys in its composer"
    );
}

/// Two sessions cover item 2: the latest leads, about item 1, so item 1's tab shows it with
/// item 2 chosen in its margin, the only row the inbox selects, the other session "Also in"
/// for item 2 (not item 1's). Item 1, which a session is about, shows in its tab with that
/// session, though a third links it, "Also in" for it; the inbox follows (#947).
#[gpui_kit::test]
fn an_item_two_sessions_cover_leads_to_the_latest_even_in_another_items_tab(cx: &mut TestAppContext) {
    let (dir, window, workspace) = inbox_of_three(cx);
    let engine = engine(cx, &workspace);
    let start = |about: Option<u64>| {
        let options = gargouille_model::agent::StartOptions {
            about: about.map(|n| gargouille_model::agent::SessionAbout::Item(key(n))),
            ..Default::default()
        };
        futures::executor::block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap()
    };
    // The oldest: about nothing, linked to item 1.
    let third = start(None);
    futures::executor::block_on(engine.link_item(third, key(1))).unwrap();
    // The older: about nothing, linked to items 2 and 3.
    let older = start(None);
    futures::executor::block_on(engine.link_items(older, vec![key(2), key(3)])).unwrap();
    // The latest: about item 1, linked to item 2.
    let latest = start(Some(1));
    futures::executor::block_on(engine.link_item(latest, key(2))).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let list = shell.sessions().read(cx).list().read(cx);
        list.latest_linking(&key(2)) == Some(latest) && list.linking(&key(1), None).any(|row| row.key == third)
    });

    // What is in front: the session shown, the rows chosen in the margin and the inbox, the
    // sessions "Also in".
    let shown = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let active = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let selected = |id: gpui_kit::ElementId| window.try_find(id).and_then(|row| row.selected()) == Some(true);
            let margin: Vec<u64> = (1..=3).filter(|&n| selected(link_id(&key(n)))).collect();
            let inbox: Vec<u64> = (1..=3).filter(|&n| selected(row_id(n))).collect();
            let also_in: Vec<SessionKey> = [third, older, latest]
                .into_iter()
                .filter(|session| {
                    in_margin(
                        window,
                        &gpui_kit::ElementId::Name(format!("also-in-{}", session.0).into()),
                    )
                })
                .collect();
            (active, margin, inbox, also_in)
        })
        .unwrap()
    };

    click(cx, window, row_id(2));
    // Its tab opens now: its session's links are read in the background.
    wait_until(cx, window, |window, _| {
        window.try_find(link_id(&key(2))).and_then(|row| row.selected()) == Some(true)
    });
    assert_eq!(
        shown(cx),
        (Some(latest), vec![2], vec![2], vec![older]),
        "item 2: the latest"
    );
    assert_eq!(
        tabs(cx, window),
        [("Work on acme/widget#1".to_owned(), true)],
        "the latest shows in its item's tab"
    );

    click(cx, window, row_id(1));
    assert_eq!(
        shown(cx),
        (Some(latest), vec![1], vec![1], vec![third]),
        "item 1: its own session, in its tab"
    );
    assert_eq!(tabs(cx, window), [("Work on acme/widget#1".to_owned(), true)]);
}

/// [`draft_with_chosen`], then its first message sent: the session it started. Its key.
fn start_with_chosen(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    numbers: &[u64],
) -> SessionKey {
    draft_with_chosen(cx, window, workspace, numbers);
    send_draft(cx, window, "what do they share?");
    let mut started = None;
    wait_until(cx, window, |_, cx| {
        started = workspace.read(cx).shell().unwrap().read(cx).active_session();
        started.is_some()
    });
    started.unwrap()
}

/// In a session about several items, an item clicked where it is named (its chip in the
/// conversation) shows in the session's margin, chosen there with its details under the list,
/// and no tab opens; its menu's "Open" opens its tab; one the margin doesn't list opens in its
/// tab, as anywhere (#873).
#[gpui_kit::test]
fn an_item_clicked_in_a_session_about_several_shows_in_its_margin(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = inbox_of_three(cx);
    draft_with_chosen(cx, window, &workspace, &[3, 1]);
    send_draft(
        cx,
        window,
        "compare https://example.com/acme/widget/pull/3 with https://example.com/acme/widget/pull/2",
    );
    let mut chips = (None, None);
    wait_until(cx, window, |window, cx| {
        chips = (chip_of(window, "acme/widget#3"), chip_of(window, "acme/widget#2"));
        workspace.read(cx).shell().unwrap().read(cx).active_session().is_some()
            && window.try_find(link_id(&key(3))).is_some()
            && chips.0.is_some()
            && chips.1.is_some()
    });
    let (three, two) = (chips.0.unwrap().1, chips.1.unwrap().1);
    let before = tabs(cx, window);

    // A click on #3's chip: shown in the margin, its row chosen, its details under the list.
    click(cx, window, three.clone());
    assert_eq!(tabs(cx, window), before, "no tab opened");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(link_id(&key(3))).selected(),
            Some(true),
            "chosen in its list"
        );
        assert!(in_margin(window, &"item-header".into()), "its details under the list");
    })
    .unwrap();

    // Its menu's "Open": its tab.
    cx.update_window(window, |_, window, cx| window.right_click(three, cx))
        .unwrap();
    click_labelled(cx, window, "Open");
    assert!(
        tabs(cx, window).contains(&("acme/widget#3".to_owned(), true)),
        "its menu opens its tab: {:?}",
        tabs(cx, window)
    );

    // Back in the session, #2 (which it doesn't link): its tab.
    let session_tab = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Tab)
                .into_iter()
                .find(|tab| tab.label().is_some_and(|label| label.starts_with("Session")))
                .and_then(|tab| tab.path().last().cloned())
        })
        .unwrap()
        .expect("the session's tab");
    click(cx, window, session_tab);
    let two = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            chip_of(window, "acme/widget#2").map(|(_, id)| id)
        })
        .unwrap()
        .unwrap_or(two);
    click(cx, window, two);
    assert!(
        tabs(cx, window).contains(&("acme/widget#2".to_owned(), true)),
        "its own tab: {:?}",
        tabs(cx, window)
    );
}

/// The chips of `references` in the conversation, once all are drawn (one the inbox doesn't hold
/// is read by its key once the reads are quiet).
fn chips_of(cx: &mut TestAppContext, window: AnyWindowHandle, references: &[&str]) -> Vec<gpui_kit::ElementId> {
    let mut chips = Vec::new();
    wait_with_clock(cx, window, |window, _| {
        chips = references
            .iter()
            .filter_map(|reference| chip_of(window, reference).map(|(_, id)| id))
            .collect();
        chips.len() == references.len()
    });
    chips
}

/// In an item's tab, an item named in its conversation that the item links shows in the margin,
/// chosen there, even folded under "Merged or closed" (its header then names it), and its menu
/// opens its tab though no inbox holds it; one the item doesn't link opens in its tab (#873).
#[gpui_kit::test]
fn an_item_clicked_in_an_items_conversation_shows_in_its_margin_when_it_links_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    // #2, merged, is in no inbox: read by its key, as #1 links it.
    let mut merged = entry(2, Reason::Other).item;
    merged.state = ItemState::Merged;
    fake.found.lock().unwrap().push(merged);
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    open_pull_request_tab(cx, window, &workspace);
    send_from_start(
        cx,
        window,
        "compare https://example.com/acme/widget/pull/2 with https://example.com/acme/widget/pull/3",
    );
    let chips = chips_of(cx, window, &["acme/widget#2", "acme/widget#3"]);
    let before = tabs(cx, window);

    // #2, which #1 fixes, merged: chosen in the margin, folded, so its header names it.
    click(cx, window, chips[0].clone());
    assert_eq!(tabs(cx, window), before, "no tab opened");
    wait_until(cx, window, |window, _| {
        window
            .try_find("item-header")
            .is_some_and(|header| header.label().is_some_and(|label| label.contains("Change 2")))
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(child_of("item-header", "reference")).label(),
            Some("acme/widget#2"),
            "its row is folded under Merged or closed: its header names it"
        );
    })
    .unwrap();

    // Its menu, though the inbox doesn't hold it: "Open" opens its tab.
    cx.update_window(window, |_, window, cx| window.right_click(chips[0].clone(), cx))
        .unwrap();
    click_labelled(cx, window, "Open");
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#2".to_owned(), true)));

    // Back in #1's tab, #3, which #1 doesn't link: its tab.
    click(cx, window, row_id(1));
    let three = chips_of(cx, window, &["acme/widget#3"]).remove(0);
    click(cx, window, three);
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#3".to_owned(), true)));
}

/// A session's own tab about an item lists only that item: one the item links, named in the
/// conversation, opens in its tab, as the margin has no row for it (#873).
#[gpui_kit::test]
fn an_item_clicked_in_a_session_tab_about_an_item_shows_in_its_margin_only_when_listed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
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
    wait_until(cx, window, |window, _| window.try_find("session-panel").is_some());
    send(
        cx,
        window,
        &workspace,
        session,
        "compare https://example.com/acme/widget/pull/1 with https://example.com/acme/widget/pull/2",
    );
    let chips = chips_of(cx, window, &["acme/widget#1", "acme/widget#2"]);
    let before = tabs(cx, window);

    // #1, its item: shown in its margin.
    click(cx, window, chips[0].clone());
    assert_eq!(tabs(cx, window), before, "no tab opened");

    // #2, which #1 links but the margin doesn't list: its tab.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(link_id(&key(2))).is_none(), "no row for #2");
    })
    .unwrap();
    click(cx, window, chips[1].clone());
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#2".to_owned(), true)));
}

#[gpui_kit::test]
fn the_item_a_session_is_about_offers_neither_link_nor_unlink(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Author),
        entry(3, Reason::Mention),
    ];
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_some());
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
    // #2 linked by the user: the margin lists #1, then #2.
    futures::executor::block_on(engine.link_item(session, key(2))).unwrap();
    wait_until(cx, window, |window, _| window.try_find(link_id(&key(2))).is_some());

    // #1 is what the session is about, first in its margin: not a link the user made or removes.
    let about = shown_menu(cx, window, |window, cx| window.right_click(link_id(&key(1)), cx));
    assert!(!about.iter().any(|entry| entry.contains("this session")), "{about:?}");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    cx.run_until_parked();

    // #2, linked: it may be unlinked; #3, in the inbox only: it may be linked.
    let linked = shown_menu(cx, window, |window, cx| window.right_click(link_id(&key(2)), cx));
    assert!(
        linked.iter().any(|entry| entry == "Unlink from this session"),
        "{linked:?}"
    );
    let other = shown_menu(cx, window, |window, cx| window.right_click(row_id(3), cx));
    assert!(other.iter().any(|entry| entry == "Link to this session"), "{other:?}");
}

#[gpui_kit::test]
fn an_item_tabs_own_items_offer_neither_link_nor_unlink_in_its_session(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Author),
        entry(3, Reason::Mention),
    ];
    // #1 links #2 (it fixes it): its tab's margin lists #1, then #2.
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "hello");
    wait_until(cx, window, |window, _| {
        window.try_find("session-panel").is_some() && window.try_find(link_id(&key(2))).is_some()
    });

    // #1, the tab's item, and #2, which it links: in the session by what the tab is about.
    for own in [1, 2] {
        let menu = shown_menu(cx, window, |window, cx| window.right_click(link_id(&key(own)), cx));
        assert!(
            !menu.iter().any(|entry| entry.contains("this session")),
            "#{own}: {menu:?}"
        );
    }
    // #3, in the inbox only: it may be linked.
    let other = shown_menu(cx, window, |window, cx| window.right_click(row_id(3), cx));
    assert!(other.iter().any(|entry| entry == "Link to this session"), "{other:?}");
}

/// The row of `key` in a margin's linked list.
fn link_id(key: &ItemKey) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("link-{key}").into())
}

#[gpui_kit::test]
fn items_chosen_together_open_a_draft_reading_them_and_its_first_message_starts_it(cx: &mut TestAppContext) {
    let (dir, window, workspace) = inbox_of_three(cx);
    draft_with_chosen(cx, window, &workspace, &[3, 2, 1]);

    // Its start: every item a chip on the composer; nothing started yet.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!((1..=3).all(|n| window.try_find(draft_chip(n)).is_some()));
    })
    .unwrap();
    let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "nothing stored");
    assert!(!dir.0.join("sessions").exists(), "no folder made");

    // Item 2 left out: its chip goes, and the first message carries the others.
    click(cx, window, gpui_kit::ElementId::from((draft_chip(2), "remove")));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(draft_chip(2)).is_none(), "left out");
        assert!(window.try_find(draft_chip(3)).is_some() && window.try_find(draft_chip(1)).is_some());
    })
    .unwrap();
    send_draft(cx, window, "what do they share?");
    let mut session = None;
    wait_until(cx, window, |_, cx| {
        session = workspace.read(cx).shell().unwrap().read(cx).active_session();
        session.is_some()
    });
    let session = session.unwrap();

    // With the default agent, in a new folder under the data directory's `sessions`, linked to
    // the items it read.
    let summary = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| summary.key == session)
        .unwrap();
    assert_eq!(summary.agent, "fake", "the default agent");
    assert_eq!(summary.folder.parent(), Some(dir.0.join("sessions").as_path()));
    assert_eq!(
        links_of(cx, &workspace, session),
        [3, 1]
            .map(|n| (key(n), gargouille_model::agent::LinkState::Linked))
            .to_vec()
    );
    let mut sent = Vec::new();
    for _ in 0..300 {
        sent = user_messages(cx, &workspace, session);
        if !sent.is_empty() {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(sent, ["what do they share?"]);
    let transcript = futures::executor::block_on(engine(cx, &workspace).session(session))
        .unwrap()
        .unwrap();
    let system_prompt = transcript.system_prompt.as_deref().unwrap_or_default();
    assert!(
        system_prompt.contains("This session is about 2 items"),
        "{system_prompt}"
    );
    assert!(
        system_prompt.contains("acme/widget#3") && system_prompt.contains("acme/widget#1"),
        "{system_prompt}"
    );
    assert!(!system_prompt.contains("acme/widget#2"), "left out: {system_prompt}");
    let chips: Vec<&str> = transcript
        .entries
        .iter()
        .find_map(|entry| match &entry.entry {
            gargouille_model::agent::Entry::Message {
                role: gargouille_model::agent::MessageRole::User,
                content,
                ..
            } => Some(
                content
                    .iter()
                    .filter_map(|block| match block {
                        gargouille_model::agent::PromptBlock::ResourceLink { name, .. } => Some(name.as_str()),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    assert_eq!(chips, ["acme/widget#3", "acme/widget#1"]);
    wait_until(cx, window, |window, _| {
        window.try_find("session-start").is_none() && window.try_find("session-conversation").is_some()
    });
}

fn draft_chip(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("draft-chip-{}", key(number)).into())
}

/// A session linked to the inbox's rows `numbers` from its start, nothing said yet, started in
/// `folder` through the engine (as one started before drafts was) and opened in its tab.
fn session_on_its_start(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    folder: &Path,
    numbers: &[u64],
) -> SessionKey {
    let session = futures::executor::block_on(engine(cx, workspace).start_session(
        "fake".into(),
        folder.to_path_buf(),
        gargouille_model::agent::StartOptions {
            links: numbers.iter().map(|&n| key(n)).collect(),
            ..gargouille_model::agent::StartOptions::default()
        },
    ))
    .unwrap();
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    session
}

#[gpui_kit::test]
fn a_chip_removed_unlinks_its_item_and_stays_removed_after_a_restart(cx: &mut TestAppContext) {
    let (dir, window, workspace) = inbox_of_three(cx);
    let session = session_on_its_start(cx, window, &workspace, &dir.0, &[3, 2, 1]);
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(session_chip(n)).is_some())
    });
    click(cx, window, session_chip_remove(2));

    // Unlinked, through the engine: the margin no longer lists it, its chip goes.
    let mut links = Vec::new();
    for _ in 0..200 {
        links = links_of(cx, &workspace, session);
        if links.contains(&(key(2), gargouille_model::agent::LinkState::Dismissed)) {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        links.contains(&(key(2), gargouille_model::agent::LinkState::Dismissed)),
        "{links:?}"
    );
    wait_until(cx, window, |window, _| {
        window.try_find(session_chip(2)).is_none()
            && !in_margin(window, &gpui_kit::ElementId::Name(link_row(2).into()))
            && in_margin(window, &gpui_kit::ElementId::Name(link_row(3).into()))
    });

    // Gargouille started again: the session's start still leaves it out.
    let before = engine_of(cx, &workspace);
    cx.update(|cx| workspace.update(cx, |workspace, cx| workspace.restart(cx)));
    wait_until(cx, window, |_, cx| {
        workspace.read(cx).engine().map(|engine| Arc::as_ptr(engine) as usize) != before
            && workspace.read(cx).shell().is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(session_chip(3)).is_some() && window.try_find(session_chip(1)).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(session_chip(2)).is_none(), "still left out");
    })
    .unwrap();
}

/// The fold's button under the chips of a draft, if it shows: its name and whether it
/// has the focus.
fn draft_fold_button(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<(String, bool)> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find("draft-composer-attachments-more").map(|button| {
            (
                button.label().unwrap_or_default().to_owned(),
                button.focused() == Some(true),
            )
        })
    })
    .unwrap()
}

/// The items of `count` whose chip is drawn on a session's start.
fn draft_chips_drawn(cx: &mut TestAppContext, window: AnyWindowHandle, count: u64) -> Vec<u64> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        (1..=count)
            .filter(|&n| window.try_find(draft_chip(n)).is_some())
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
fn thirty_items_chosen_together_fold_into_two_lines_of_chips_on_the_composer(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=30).map(|n| entry(n, Reason::ReviewRequested)).collect();
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    // The 30 chosen together, as the selection bar gives them.
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| {
            shell.open_draft((1..=30).map(key).collect(), window, cx);
        });
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("draft-start").is_some() && window.try_find(draft_chip(1)).is_some()
    });

    // The chips are the composer's, folded past two lines: the first ones show, then "+N more".
    let shown = draft_chips_drawn(cx, window, 30);
    assert!(!shown.is_empty() && shown.len() < 30, "some fold: {shown:?}");
    assert_eq!(
        shown,
        (1..=shown.len() as u64).collect::<Vec<_>>(),
        "the first ones show"
    );
    let more = format!("+{} more", 30 - shown.len());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let composer = gpui_kit::ElementId::Name("draft-composer".into());
        assert!(
            window.find(draft_chip(1)).path().contains(&composer),
            "a chip of the composer"
        );
        let mut tops: Vec<_> = shown
            .iter()
            .map(|&n| window.find(draft_chip(n)).bounds().top())
            .chain([window.find("draft-composer-attachments-more").bounds().top()])
            .collect();
        tops.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        tops.dedup();
        assert_eq!(tops.len(), 2, "two lines, the button on the second");
        // What #603 is about: the composer, field and all, stays in the window.
        let composer = window.find("draft-composer").bounds();
        assert!(
            composer.top() >= gpui_kit::Pixels::ZERO && composer.bottom() <= window.viewport_size().height,
            "the composer is in the window: {composer:?}"
        );
    })
    .unwrap();
    assert_eq!(draft_fold_button(cx, window), Some((more.clone(), false)));

    // Keyboard reachable: Tab gets to it, Enter shows every chip, Space folds them back.
    tab_to(
        cx,
        window,
        &gpui_kit::ElementId::Name("draft-composer-attachments-more".into()),
    );
    assert_eq!(draft_fold_button(cx, window), Some((more.clone(), true)));
    press(cx, window, "enter");
    assert_eq!(draft_chips_drawn(cx, window, 30).len(), 30, "Enter shows them all");
    assert_eq!(
        draft_fold_button(cx, window),
        Some(("Show fewer".to_owned(), true)),
        "the focus stays on it"
    );
    press(cx, window, "space");
    assert_eq!(draft_chips_drawn(cx, window, 30), shown, "Space folds them back");
    assert_eq!(draft_fold_button(cx, window), Some((more, true)));

    // × on a chip while folded: the next one takes its room, the count follows.
    click(cx, window, gpui_kit::ElementId::from((draft_chip(1), "remove")));
    wait_until(cx, window, |window, _| window.try_find(draft_chip(1)).is_none());
    let now = draft_chips_drawn(cx, window, 30);
    let next = shown.len() as u64 + 1;
    assert!(now.contains(&next), "the next chip shows: {now:?}");
    let more = format!("+{} more", 29 - now.len());
    assert_eq!(
        draft_fold_button(cx, window).map(|(name, _)| name),
        Some(more),
        "the count drops"
    );
}

/// An inbox of three reviews asked whose default agent is `command`, once drawn.
fn inbox_of_three_with_agent(
    cx: &mut TestAppContext,
    command: &dyn Fn(&TempDir) -> String,
) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=3).map(|n| entry(n, Reason::ReviewRequested)).collect();
    let mut file = gargouille_engine::AgentsFile::open(&dir.0.join("agents.toml")).unwrap();
    file.set_agent(&gargouille_engine::NewAgent {
        id: "fake".into(),
        name: "Fake".into(),
        command: command(&dir),
        args: Vec::new(),
        env: Vec::new(),
    })
    .unwrap();
    file.set_default(Some("fake")).unwrap();
    file.save().unwrap();
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(row_id(n)).is_some())
    });
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    (dir, window, workspace)
}

#[gpui_kit::test]
fn items_chosen_open_their_draft_even_when_its_agent_cannot_start_and_its_first_message_says_why(
    cx: &mut TestAppContext,
) {
    let (dir, window, workspace) = inbox_of_three_with_agent(cx, &|_| "gargouille-no-such-agent".into());
    draft_with_chosen(cx, window, &workspace, &[3, 1]);
    send_draft(cx, window, "keep this");
    wait_until(cx, window, |window, _| {
        window.try_find(gpui_kit::ElementId::from("draft-problem")).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(draft_chip(3)).is_some() && window.try_find(draft_chip(1)).is_some());
    })
    .unwrap();
    assert_eq!(draft_text(cx, &workspace), "keep this", "the text stays");
    let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "no session");
    assert!(!dir.0.join("sessions").exists(), "no folder made");
}

#[gpui_kit::test]
fn new_sessions_folders_go_under_the_root_settings_toml_names_and_settings_changes_it(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = (1..=3).map(|n| entry(n, Reason::ReviewRequested)).collect();
    write_agents(&dir, &[]);
    let first_root = dir.0.join("first-root");
    std::fs::write(
        dir.0.join("settings.toml"),
        format!(
            "version = 1\n\n[sessions]\nroot = {:?}\n",
            first_root.display().to_string()
        ),
    )
    .unwrap();
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(row_id(n)).is_some())
    });
    let session = start_with_chosen(cx, window, &workspace, &[2, 1]);
    let folder = |cx: &mut TestAppContext, session| {
        let model = session_model(cx, &workspace, session);
        let mut folder = None;
        wait_until(cx, window, |_, cx| {
            folder = model.read(cx).summary().map(|summary| summary.folder.clone());
            folder.is_some()
        });
        folder.unwrap()
    };
    assert_eq!(folder(cx, session).parent(), Some(first_root.as_path()));

    // Settings › Agents shows it, and changes it: written to `settings.toml`.
    click(cx, window, "open-settings");
    click(cx, window, settings_row("agents"));
    wait_until(cx, window, |window, _| window.try_find("sessions-root").is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            painted(window).contains(&first_root.display().to_string()),
            "{}",
            painted(window)
        );
    })
    .unwrap();
    click(cx, window, "sessions-root-edit");
    let second_root = dir.0.join("second-root");
    cx.update_window(window, |_, window, cx| {
        window.click("sessions-root-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.input(&second_root.display().to_string(), cx);
    })
    .unwrap();
    click(cx, window, gpui_kit::ElementId::from(("dialog-action", 1usize)));
    let written = std::fs::read_to_string(dir.0.join("settings.toml")).unwrap();
    let parsed =
        <gargouille::config::app_settings::AppSettings as gargouille::config::toml_file::VersionedFile>::parse(
            &written,
        )
        .unwrap()
        .0;
    assert_eq!(
        parsed.sessions_root.as_deref(),
        Some(second_root.as_path()),
        "{written}"
    );

    // The next session goes there.
    close_settings(cx, window);
    click(cx, window, "place-inbox");
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    let next = start_with_chosen(cx, window, &workspace, &[3, 1]);
    assert_eq!(folder(cx, next).parent(), Some(second_root.as_path()));
}

fn session_chip(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("session-start-chip-{}", key(number)).into())
}

fn session_chip_remove(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::from((session_chip(number), "remove"))
}

#[gpui_kit::test]
fn a_views_list_chooses_rows_and_starts_a_session_with_them(cx: &mut TestAppContext) {
    let (_dir, window, workspace, _) = open_views_after(cx, views_fake(), |dir| write_agents(dir, &[]));
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| {
        window.try_find(view_row(1)).is_some() && window.try_find(view_row(3)).is_some()
    });
    click(cx, window, view_row(1));
    let toggle = secondary_key(cx);
    click_with(cx, window, view_row(3), toggle);
    let page = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.active_view().unwrap().clone()
    });
    let chosen = |cx: &mut TestAppContext| cx.update(|cx| numbers(&page.read(cx).chosen(cx)));
    assert_eq!(chosen(cx), [1, 3]);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("view-selection-start").label(),
            Some("Start a session with 2 items")
        );
    })
    .unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    click(cx, window, "view-selection-start");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("draft-panel").is_some(), "its draft opens at once");
        assert!([1, 3].iter().all(|&n| window.try_find(draft_chip(n)).is_some()));
    })
    .unwrap();
    assert_eq!(chosen(cx), Vec::<u64>::new(), "the selection ends");
    let sessions = futures::executor::block_on(engine(cx, &workspace).sessions()).unwrap();
    assert_eq!(sessions.len(), 0, "nothing started before its first message");
}

#[gpui_kit::test]
fn rows_chosen_stay_chosen_while_a_filter_hides_them_and_the_bar_says_so(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let titled = |n: u64, title: &str| {
        let mut entry = entry(n, Reason::ReviewRequested);
        entry.item.title = title.to_owned();
        entry
    };
    *fake.entries.lock().unwrap() = vec![
        titled(1, "Cache the reader"),
        titled(2, "Cache the writer"),
        titled(3, "Unrelated fix"),
    ];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| {
        (1..=3).all(|n| window.try_find(row_id(n)).is_some())
    });
    let toggle = secondary_key(cx);
    click(cx, window, row_id(3));
    click_with(cx, window, row_id(2), toggle);
    click_with(cx, window, row_id(1), toggle);
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2, 1]);

    // A filter hiding one of them keeps it chosen, and the bar says it is hidden.
    let inbox = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).inbox().clone());
    cx.update_window(window, |_, window, cx| {
        inbox.update(cx, |inbox, cx| {
            inbox.toggle_search(window, cx);
            inbox.search("cache", cx);
        });
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_none());
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2, 1], "none dropped by the filter");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let said = said_label(window, "inbox-selection").unwrap_or_default();
        assert!(
            said.contains("3 selected") && said.contains("1 hidden by the filter"),
            "{said}"
        );
    })
    .unwrap();

    // The filter closed: all three show chosen again.
    cx.update_window(window, |_, window, cx| {
        inbox.update(cx, |inbox, cx| inbox.toggle_search(window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    assert_eq!(chosen_in_inbox(cx, &workspace), [3, 2, 1]);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(row_id(3)).selected(), Some(true));
        let said = said_label(window, "inbox-selection").unwrap_or_default();
        assert!(said.contains("3 selected") && !said.contains("hidden"), "{said}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_views_filter_keeps_the_rows_chosen(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_views(cx);
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| {
        window.try_find(view_row(1)).is_some() && window.try_find(view_row(3)).is_some()
    });
    click(cx, window, view_row(1));
    let toggle = secondary_key(cx);
    click_with(cx, window, view_row(3), toggle);
    let chosen = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = workspace.read(cx).shell().unwrap().read(cx);
            numbers(&shell.active_view().unwrap().read(cx).chosen(cx))
        })
    };
    assert_eq!(chosen(cx), [1, 3]);
    write_in(cx, window, "view-filter-input", "is:draft");
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_none());
    assert_eq!(chosen(cx), [1, 3], "hidden, still chosen");
    cx.update_window(window, |_, window, cx| {
        window.click("view-filter-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.press("backspace", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    assert_eq!(chosen(cx), [1, 3]);
}
