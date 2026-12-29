//! An item's tab as a page: the conversation in the reading column, the item in the margin (#269).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gargouille::{Setup, Workspace};
use gargouille_model::{ItemKey, ItemState, Reason, Section};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Pixels, Role, TestAppContext, Window};

use crate::support::{
    Fake, NO_PLACE, SECONDARY, SOURCES, TempDir, checked_items, child, child_of, choose_in_menu, click, close_menu,
    engine, entry, field_value, focused, groups, in_margin, key, labels, link_of, link_row, linked_details, links_of,
    margin, menu_items, open, open_from_its_row, open_items, open_items_with, open_workspace, painted, panel_shown,
    rail_selected, row_id, send, session_model, session_starts, settings_row, settings_title, settle, setup,
    shown_menu, tab_to, tab_to_field, tabs, wait_until, wait_with_clock, write_agents, write_first_message,
    write_named_agents,
};
#[cfg(unix)]
use crate::support::{fake_agent, slow_agent};

/// The buttons in the item's head in the margin, by label, in order.
fn head_buttons(window: &Window) -> Vec<String> {
    let (margin, header) = (margin(), gpui_kit::ElementId::from("item-header"));
    window
        .elements()
        .iter()
        .filter(|element| {
            element.role() == Some(Role::Button) && element.path().contains(&margin) && element.path().contains(&header)
        })
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

/// Whether the item's head in the margin has drawn its actions (Done, once the item is read).
fn head_drawn(window: &Window) -> bool {
    head_buttons(window).iter().any(|label| label == "Done")
}

/// The item's head in the margin offers only what it does to the item (Done, its menu), and no
/// text in the margin offers a session.
#[track_caller]
fn assert_head_offers_no_session(window: &Window, place: &str) {
    assert_eq!(head_buttons(window), ["More", "Done"], "{place}");
    let margin = margin();
    let offers: Vec<String> = gpui_kit::base::test_support::texts(window)
        .iter()
        .filter(|text| text.path().contains(&margin))
        .map(|text| text.text().to_owned())
        .filter(|text| text.contains("Work on this with an agent") || text.contains("Start a session"))
        .collect();
    assert!(offers.is_empty(), "{place}: {offers:?}");
}

fn chip_id(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("start-chip-{}", key(number)).into())
}

#[gpui_kit::test]
fn an_item_tab_is_a_page_its_conversation_in_the_column_the_item_in_the_margin(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    wait_until(cx, window, |window, _| {
        window.try_find(link_of(2)).is_some() && head_drawn(window)
    });
    cx.update_window(window, |_, window, _| {
        // The margin: a landmark named after the item, its linked items on top, the item under them.
        let margin = window.find(margin());
        assert_eq!(margin.role(), Some(Role::Complementary));
        assert_eq!(margin.label(), Some("Linked to acme/widget#1"));
        assert!(
            window.try_find("details-region").is_none(),
            "no details panel at the window's edge"
        );
        assert_eq!(window.find(child("linked", "header")).expanded(), Some(true));
        let own = window.find(link_of(1));
        assert_eq!(own.selected(), Some(true), "the item itself, chosen");
        assert_eq!(own.label(), Some("acme/widget#1, Change 1"));
        assert_eq!(
            window.find(link_of(2)).label(),
            Some("acme/widget#2, fixed by this, Change 2"),
            "what it links, with how"
        );
        for id in ["item-header", "item-done", "item-more"] {
            assert!(in_margin(window, &id.into()), "{id} is in the margin");
        }
        // Each row opens its item in the browser, and has its menu: the head does not repeat it.
        for (number, reference) in [(1, "acme/widget#1"), (2, "acme/widget#2")] {
            let row = link_row(number);
            assert_eq!(
                window.find(child_of(&row, "browse")).label(),
                Some(format!("Open {reference} in the browser").as_str())
            );
            assert_eq!(
                window.find(child_of(&row, "more")).label(),
                Some(format!("More on {reference}").as_str())
            );
        }
        assert!(window.try_find("item-open").is_none(), "not in the head: on its row");
        assert_head_offers_no_session(window, "its conversation starts in the column");
        assert!(window.try_find_by_label("Facts").is_some(), "its sections under it");
        assert!(
            window.try_find_by_label("Links").is_none(),
            "its links are on top, not a section"
        );
        // The conversation's column, left of the margin.
        let start = window.find("start");
        assert!(!in_margin(window, &"start".into()));
        assert!(
            start.bounds().right() <= margin.bounds().left(),
            "the column, then the margin"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_linked_rows_hover_action_opens_its_item_in_the_browser(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(child_of(&link_row(2), "browse"), cx);
    })
    .unwrap();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/acme/widget/pull/2")
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("item-header").label(),
            Some("Change 1"),
            "the row's own: the item shown stays"
        );
    })
    .unwrap();
}

/// An item linking nothing: its margin has no top part, neither a list repeating the item nor
/// the rule under it; the item starts at the margin's top (#768), and its head's menu opens it in
/// the browser (#441).
#[gpui_kit::test]
fn an_item_linking_nothing_has_no_list_on_top_and_opens_in_the_browser_from_its_menu(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(vec![Section::Description("Alone.".into())]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        gpui_kit::base::test_support::texts(window)
            .iter()
            .any(|text| text.text() == "Alone.")
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(child("linked", "header")).is_none(),
            "no list of linked items"
        );
        assert!(window.try_find(link_of(1)).is_none(), "the item isn't repeated on top");
        let margin = window.find(margin());
        assert_eq!(margin.role(), Some(Role::Complementary), "still a landmark");
        assert_eq!(margin.label(), Some("Linked to acme/widget#1"));
        let header = window.find("item-header").bounds();
        let path = margin.path().to_vec();
        let above: Vec<String> = window
            .elements()
            .iter()
            .filter(|element| element.path().starts_with(&path) && element.path().len() > path.len())
            .filter(|element| element.bounds().bottom() <= header.top())
            .map(|element| format!("{:?}", element.path().last()))
            .collect();
        assert_eq!(above, Vec::<String>::new(), "nothing in the margin above the item");
        let padding = gargouille_ui::tokens::Space::Md.rems().to_pixels(window.rem_size());
        let gap = header.top() - margin.bounds().top();
        // Only the margin's own padding above the item, to the pixel's rounding.
        assert!(
            (f32::from(gap) - f32::from(padding)).abs() < 1.,
            "the item from the margin's top: {gap:?} for {padding:?}"
        );
        assert!(window.try_find("item-open").is_none(), "no open icon in the head");
    })
    .unwrap();
    let items = menu_items(cx, window, "item-more");
    assert_eq!(labels(&items), ["Open in the browser", "Copy link"]);
    let browse = items[0].1.clone();
    cx.update_window(window, |_, window, cx| window.click(browse, cx))
        .unwrap();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/acme/widget/pull/1")
    );
}

/// An item linking nothing gets its list back, its own row first, once its session's agent
/// offers another item; dismissed, the list goes again (#441).
#[gpui_kit::test]
fn an_item_linking_nothing_lists_what_its_agent_offers_and_drops_the_list_once_dismissed(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    *fake.details.lock().unwrap() = Some(vec![Section::Description("Alone.".into())]);
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("item-header").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find(child("linked", "header")).is_none(),
            "nothing listed yet"
        );
    })
    .unwrap();
    write_first_message(cx, window, "tool opened https://example.com/acme/widget/pull/2");
    session_starts(cx, window);
    let dismiss = child_of(&link_row(2), "dismiss");
    wait_until(cx, window, |window, _| window.try_find(dismiss.clone()).is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(child("linked-offered", "header")).is_some(),
            "the offer, on top"
        );
        let own = window.find(link_of(1)).bounds();
        assert!(
            own.bottom() <= window.find("item-header").bounds().top(),
            "its own row first, above the item"
        );
    })
    .unwrap();

    click(cx, window, dismiss);
    wait_until(cx, window, |window, _| {
        window.try_find(child("linked-offered", "header")).is_none()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find(child("linked", "header")).is_none(),
            "nothing but the item again: no list"
        );
        assert!(window.try_find(link_of(1)).is_none());
    })
    .unwrap();
}

/// A linked item chosen, then no longer linked: the list stays, so the tab's own item can be
/// chosen again; once it is, the list goes (#441).
#[gpui_kit::test]
fn a_chosen_item_no_longer_linked_keeps_the_list_until_the_tabs_item_is_chosen_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    *fake.details.lock().unwrap() = Some(linked_details());
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());
    click(cx, window, link_of(2));
    wait_until(cx, window, |window, _| {
        window
            .try_find("item-header")
            .and_then(|header| header.label().map(str::to_owned))
            == Some("acme/widget#2, Change 2, Open pull request".into())
    });

    // The item, read again, links nothing any more.
    *fake.details.lock().unwrap() = Some(vec![Section::Description("Alone.".into())]);
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.refresh_details(key(1))).unwrap();
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_none());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("item-header").label(),
            Some("Change 2"),
            "what was chosen is still shown"
        );
        assert_eq!(
            window.find(child_of("item-header", "reference")).label(),
            Some("acme/widget#2"),
            "no row names it now: its header does"
        );
        assert!(
            window.try_find(link_of(1)).is_some(),
            "with the way back to the tab's item"
        );
    })
    .unwrap();

    click(cx, window, link_of(1));
    wait_until(cx, window, |window, _| {
        window.try_find(child("linked", "header")).is_none()
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-header").label(), Some("Change 1"));
    })
    .unwrap();
}

/// A linked row's ⋯ opens the same menu as a right click on it.
#[gpui_kit::test]
fn a_linked_rows_more_opens_its_menu(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());
    let row = link_row(2);
    let more = shown_menu(cx, window, |window, cx| window.click(child_of(&row, "more"), cx));
    let right = shown_menu(cx, window, |window, cx| window.right_click(link_of(2), cx));
    assert_eq!(more.first().map(String::as_str), Some("Open"));
    assert!(more.iter().any(|label| label == "Mark done"), "{more:?}");
    assert_eq!(more, right);
}

/// A linked item the inbox doesn't hold still has its menu (⋯ and a right click), without the
/// inbox's moves; one without a page on the web has no Open in the browser.
#[gpui_kit::test]
fn a_linked_item_outside_the_inbox_has_its_menu_and_opens_only_a_web_page(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let mut never_synced = entry(2, Reason::Other).item;
    never_synced.title = "Read by its key".into();
    never_synced.url = "mailto:someone@example.com".into();
    fake.found.lock().unwrap().push(never_synced);
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, _) = open_item_one(cx, setup(&dir, &fake, SOURCES));
    wait_with_clock(
        cx,
        window,
        link_says(2, "acme/widget#2, fixed by this, Read by its key"),
    );
    let row = link_row(2);
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find(child_of(&row, "browse")).is_none(),
            "no page on the web: nothing to open"
        );
        assert_eq!(
            window.find(child_of(&row, "more")).label(),
            Some("More on acme/widget#2")
        );
        assert!(window.try_find(child_of(&link_row(1), "browse")).is_some());
    })
    .unwrap();
    let more = shown_menu(cx, window, |window, cx| window.click(child_of(&row, "more"), cx));
    let right = shown_menu(cx, window, |window, cx| window.right_click(link_of(2), cx));
    assert_eq!(more, ["Open", "Mark done"]);
    assert_eq!(more, right);
}

/// An item's head never offers a session about it: its conversation starts in its tab's column,
/// a linked item chosen in the margin opens in its own tab, a session's tab is one already, and
/// a tab showing a session has its composer.
#[gpui_kit::test]
fn an_items_head_never_starts_a_session(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        head_drawn(window)
            && window.try_find(link_of(2)).is_some()
            && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("start").is_some());
        assert_head_offers_no_session(window, "it starts in the column");
    })
    .unwrap();
    // A linked item chosen in the margin: its tab is where its conversation starts.
    cx.update_window(window, |_, window, cx| window.click(link_of(2), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find("item-header")
            .is_some_and(|header| header.label() == Some("acme/widget#2, Change 2, Open pull request"))
            && head_drawn(window)
    });
    cx.update_window(window, |_, window, _| {
        assert_head_offers_no_session(window, "not for a linked item");
    })
    .unwrap();
    cx.update_window(window, |_, window, cx| window.click(link_of(1), cx))
        .unwrap();
    // Its tab shows a session: still nothing in its head.
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    let session = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    wait_until(cx, window, |window, _| {
        painted(window).contains("Hello, world") && head_drawn(window)
    });
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("start").is_none(), "the column shows the session");
        assert_head_offers_no_session(window, "not while its tab shows a session");
    })
    .unwrap();
    // The session in a tab of its own, the item in its margin: it is a session already.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-w"));
    assert_eq!(tabs(cx, window), Vec::<(String, bool)>::new());
    cx.update_window(window, |_, window, cx| {
        let shell = workspace.read(cx).shell().unwrap().clone();
        shell.update(cx, |shell, cx| shell.open_session(session, window, cx));
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find("session-panel").is_some() && head_drawn(window)
    });
    cx.update_window(window, |_, window, _| {
        assert_head_offers_no_session(window, "not in a session's tab");
    })
    .unwrap();
}

/// Whether linked item `number`'s row says `label`.
fn link_says(number: u64, label: &'static str) -> impl FnMut(&mut Window, &mut App) -> bool {
    move |window, _| {
        window
            .try_find(link_of(number))
            .and_then(|row| row.label().map(str::to_owned))
            .as_deref()
            == Some(label)
    }
}

/// A linked item chosen in the margin shows its own links as a section: each row says its
/// reference, then how it relates to the item shown, joined as the margin's rows are.
#[gpui_kit::test]
fn a_links_row_on_the_page_says_its_reference_then_its_relation(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Other)];
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, _) = open_item_one(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());
    cx.update_window(window, |_, window, cx| window.click(link_of(2), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find("link-0").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("link-0").label(),
            Some("acme/widget#2, fixed by this"),
            "the page's row reads as the margin's"
        );
    })
    .unwrap();
}

/// Opens item 1 (linking item 2) in a new window on `setup`.
fn open_item_one(cx: &mut TestAppContext, setup: Arc<Setup>) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let (window, workspace) = open_workspace(cx, setup);
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    (window, workspace)
}

/// An item read by its key in an earlier run is stored: the next run shows it without reading it
/// again.
#[gpui_kit::test]
fn a_linked_item_read_in_an_earlier_run_shows_at_the_next(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let mut never_synced = entry(2, Reason::Other).item;
    never_synced.title = "Read by its key".into();
    fake.found.lock().unwrap().push(never_synced);
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let setup = setup(&dir, &fake, SOURCES);
    let (first, _) = open_item_one(cx, Arc::clone(&setup));
    wait_with_clock(cx, first, link_says(2, "acme/widget#2, fixed by this, Read by its key"));

    // The next start: another window, another engine, on what the first stored.
    let (next, _) = open_item_one(cx, setup);
    wait_with_clock(cx, next, link_says(2, "acme/widget#2, fixed by this, Read by its key"));
    assert_eq!(*fake.looked_up.lock().unwrap(), [key(2)], "read once, in the first run");
}

/// An item that leaves its feed is still known: what links it keeps its title.
#[gpui_kit::test]
fn a_linked_item_that_leaves_its_feed_keeps_its_title(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(2, Reason::Author)];
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let (window, workspace) = open_item_one(cx, setup(&dir, &fake, SOURCES));
    wait_with_clock(cx, window, link_says(2, "acme/widget#2, fixed by this, Change 2"));

    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.sync_once()).unwrap();
    wait_until(cx, window, |window, _| window.try_find(row_id(2)).is_none());
    wait_with_clock(cx, window, link_says(2, "acme/widget#2, fixed by this, Change 2"));
    assert_eq!(
        *fake.looked_up.lock().unwrap(),
        Vec::<ItemKey>::new(),
        "stored: not read again"
    );
}

/// A linked item no feed brought is read by its key, once: its row gets its title and state,
/// and it stays out of the inbox.
#[gpui_kit::test]
fn a_linked_item_never_synced_gets_its_title(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested), entry(3, Reason::Mention)];
    let mut never_synced = entry(2, Reason::Other).item;
    never_synced.title = "Read by its key".into();
    never_synced.state = ItemState::Draft;
    fake.found.lock().unwrap().push(never_synced);
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(3)).is_some());
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();

    // The asks settle (the test's clock moves on), then it is read.
    let label = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(link_of(2))
                .and_then(|row| row.label().map(str::to_owned))
        })
        .unwrap()
    };
    let mut seen = None;
    for _ in 0..500 {
        cx.executor().advance_clock(gargouille::state::QUIET);
        cx.run_until_parked();
        seen = label(cx);
        if seen.as_deref() == Some("acme/widget#2, fixed by this, Read by its key") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen.as_deref(), Some("acme/widget#2, fixed by this, Read by its key"));
    // Drawn again and again: still asked once.
    for _ in 0..5 {
        cx.executor().advance_clock(gargouille::state::QUIET);
        let _ = label(cx);
        cx.run_until_parked();
    }
    assert_eq!(*fake.looked_up.lock().unwrap(), [key(2)]);
    assert!(
        groups(cx, window).iter().all(|(_, _, _, rows)| !rows.contains(&2)),
        "not in the inbox"
    );

    // Chosen, it shows under the list; its row's Open opens it in its tab, which shows it.
    cx.update_window(window, |_, window, cx| window.click(link_of(2), cx))
        .unwrap();
    let shown = |name: &'static str| {
        move |window: &mut Window, _: &mut App| {
            window
                .try_find("item-header")
                .is_some_and(|header| header.label() == Some(name))
        }
    };
    wait_until(cx, window, shown("acme/widget#2, Read by its key, Draft pull request"));
    open_from_its_row(cx, window, &link_row(2));
    wait_until(cx, window, shown("Read by its key"));
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#2".to_owned(), true)));
}

#[gpui_kit::test]
fn an_item_with_no_session_starts_with_what_the_agent_reads(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    wait_until(cx, window, |window, _| window.try_find(chip_id(2)).is_some());
    cx.update_window(window, |_, window, _| {
        let start = window.find("start");
        assert_eq!(start.role(), Some(Role::Group));
        assert_eq!(start.label(), Some("Start a conversation about acme/widget#1"));
        assert_eq!(window.find(chip_id(1)).label(), Some("acme/widget#1"));
        assert_eq!(window.find(chip_id(2)).label(), Some("acme/widget#2"));
        assert_eq!(
            window
                .find(child_of(&format!("start-chip-{}", key(2)), "remove"))
                .label(),
            Some("Leave out acme/widget#2")
        );
        assert!(window.try_find(("start-suggestion", 0usize)).is_some(), "things to ask");
    })
    .unwrap();
    // A chip removed: the agent will not read it.
    cx.update_window(window, |_, window, cx| {
        window.click(child_of(&format!("start-chip-{}", key(2)), "remove"), cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find(chip_id(2)).is_none());
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find(chip_id(1)).is_some(), "the others stay");
        assert!(window.try_find(link_of(2)).is_some(), "still linked, in the margin");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_first_message_starts_a_session_and_the_item_stays_in_the_margin(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(chip_id(2)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        window.click(child_of(&format!("start-chip-{}", key(2)), "remove"), cx);
    })
    .unwrap();
    // The margin, and how far under the head it starts.
    let under_head = |window: &mut Window| {
        let margin = window.find(margin()).bounds();
        (margin, margin.top() - window.find("head").bounds().bottom())
    };
    let margin_before = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            under_head(window)
        })
        .unwrap();
    tab_to_field(cx, window, "start-composer");
    cx.update_window(window, |_, window, cx| {
        window.input("what does it fix?", cx);
        window.press("enter", cx);
    })
    .unwrap();
    // No form: it starts where its start says.
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    assert_eq!(
        tabs(cx, window),
        [("Work on acme/widget#1".to_owned(), true)],
        "in the item's tab"
    );
    let session = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .expect("the tab shows its session");
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find("start").is_none(), "the conversation took the column");
        assert!(
            window.try_find("session-composer").is_some(),
            "its composer at its foot"
        );
        assert!(painted(window).contains("what does it fix?"), "the first message");
        assert!(in_margin(window, &"item-header".into()), "the item stays in the margin");
        // Exactly where it was: the session's state and actions joined the head, which kept its
        // height (#616).
        let (margin, gap) = under_head(window);
        assert_eq!(gap, margin_before.1, "right under the head, as it was");
        assert_eq!(margin, margin_before.0, "where it was, its top included");
    })
    .unwrap();
    // The agent read the item, not what was left out.
    let model = session_model(cx, &workspace, session);
    let said = cx.update(|cx| format!("{:?}", model.read(cx).entries()));
    assert!(said.contains("https://example.com/acme/widget/pull/1"), "{said}");
    assert!(!said.contains("https://example.com/acme/widget/pull/2"), "{said}");
    let about = cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let row = shell.sessions().read(cx).list().read(cx).summary(session).cloned();
        row.and_then(|row| row.about)
    });
    assert_eq!(about, Some(gargouille_model::agent::SessionAbout::Item(key(1))));
}

#[gpui_kit::test]
#[cfg(unix)]
fn a_written_first_message_goes_to_the_session_it_started(cx: &mut TestAppContext) {
    // The default agent is slow to start: another session starts meanwhile.
    let (dir, window, workspace) = open_items_with(&[1], |dir| {
        let slow = slow_agent(dir, &dir.0.join("agent-pids"), "2");
        write_named_agents(
            dir,
            &[
                ("fake", "Fake", &slow),
                ("plain", "Plain", &fake_agent().display().to_string()),
            ],
            "fake",
        );
    })(cx);
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    tab_to_field(cx, window, "start-composer");
    cx.update_window(window, |_, window, cx| {
        window.input("what does it fix?", cx);
        window.press("enter", cx);
    })
    .unwrap();
    // Meanwhile another session about the item starts elsewhere: listed, the item's tab shows
    // it (its own start's session, not kept yet, is not listed).
    let engine = engine(cx, &workspace);
    let options = gargouille_model::agent::StartOptions {
        about: Some(gargouille_model::agent::SessionAbout::Item(key(1))),
        ..Default::default()
    };
    let other = futures::executor::block_on(engine.start_session("plain".into(), dir.0.clone(), options)).unwrap();
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        shell.session_panel(other).is_some()
    });
    // The message goes to the session its start started, in a tab of its own; not to the other.
    let mut started = None;
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        started = shell.active_session().filter(|session| *session != other);
        started.is_some()
    });
    let started = started.unwrap();
    let said = |cx: &mut TestAppContext, session| {
        let model = session_model(cx, &workspace, session);
        cx.update(|cx| format!("{:?}", model.read(cx).entries()))
    };
    let mut sent = String::new();
    for _ in 0..200 {
        sent = said(cx, started);
        if sent.contains("what does it fix?") {
            break;
        }
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(sent.contains("what does it fix?"), "{sent}");
    assert_ne!(started, other, "its own session");
    let others = futures::executor::block_on(engine.session_window(other, gargouille_model::agent::Window::Last(50)))
        .unwrap()
        .map_or_default(|transcript| format!("{:?}", transcript.entries));
    assert!(!others.contains("what does it fix?"), "not the other session");
}

/// The label of the agent picker where a conversation starts, once the agents are read.
fn start_agent_once_read(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
) -> String {
    let mut label = String::new();
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let read = !shell.sessions().read(cx).list().read(cx).agents().is_empty();
        label = window
            .try_find("start-agent")
            .and_then(|picker| picker.label().map(str::to_owned))
            .unwrap_or_default();
        read && !label.is_empty()
    });
    // What the setting's value is: its name says what it sets first.
    label.strip_prefix("Agent: ").unwrap_or(&label).to_owned()
}

/// The placeholder of the composer `id`.
fn placeholder_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let composer = gpui_kit::ElementId::from(id);
        window
            .elements()
            .iter()
            .filter(|element| element.path().contains(&composer))
            .filter_map(|element| element.placeholder().map(str::to_owned))
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_agent_chosen_where_a_conversation_starts_starts_it(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_items(&[1])(cx);
    // The default agent, preselected.
    assert_eq!(start_agent_once_read(cx, window, &workspace), "Fake");
    assert_eq!(
        placeholder_of(cx, window, "start-composer"),
        ["Ask Fake about acme/widget#1"]
    );
    let items = menu_items(cx, window, "start-agent");
    let said = labels(&items);
    assert!(said.contains(&"Fake") && said.contains(&"Plain"), "{said:?}");
    assert_eq!(said.last(), Some(&"Agents in Settings"), "{said:?}");
    assert_eq!(checked_items(cx, window), ["Fake"], "the default checked");
    // Another chosen: the start says it.
    choose_in_menu(cx, window, &items, "Plain");
    wait_until(cx, window, |window, _| {
        window.find("start-agent").label() == Some("Agent: Plain")
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("start-composer").label(), Some("Message to Plain"));
    })
    .unwrap();
    assert_eq!(
        placeholder_of(cx, window, "start-composer"),
        ["Ask Plain about acme/widget#1"]
    );
    assert_eq!(
        {
            let _ = menu_items(cx, window, "start-agent");
            checked_items(cx, window)
        },
        ["Plain"]
    );
    close_menu(cx, window);
    // The session starts with it.
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    let key = cx.update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session());
    let agent = futures::executor::block_on(engine(cx, &workspace).sessions())
        .unwrap()
        .into_iter()
        .find(|summary| Some(summary.key) == key)
        .map(|summary| summary.agent);
    assert_eq!(agent.as_deref(), Some("plain"));
}

#[gpui_kit::test]
fn with_no_agent_installed_the_start_says_so_and_leads_to_the_agents_settings(cx: &mut TestAppContext) {
    // Gargouille's own agents, each replaced by one whose program is nowhere.
    let (_dir, window, workspace) = open_items_with(&[1], |dir| {
        let missing = dir.0.join("no-such-agent").display().to_string();
        write_named_agents(
            dir,
            &[
                ("opencode", "OpenCode", &missing),
                ("claude", "Claude", &missing),
                ("codex", "Codex", &missing),
            ],
            "claude",
        );
    })(cx);
    assert_eq!(start_agent_once_read(cx, window, &workspace), "No agent installed");
    let items = menu_items(cx, window, "start-agent");
    assert_eq!(
        labels(&items),
        [
            "OpenCode (not installed)",
            "Claude (not installed)",
            "Codex (not installed)",
            "Agents in Settings"
        ]
    );
    choose_in_menu(cx, window, &items, "Agents in Settings");
    wait_until(cx, window, |window, _| {
        window
            .try_find(settings_row("agents"))
            .is_some_and(|section| section.selected() == Some(true))
    });
    assert_eq!(settings_title(cx, window).as_deref(), Some("Agents"));
}

/// The window narrowed: the reading column keeps its least width ([`Width::Dock`]) beside the
/// margin; the list gives its room first, and comes back once the window is wide again.
#[gpui_kit::test]
fn a_narrow_window_keeps_the_reading_column_beside_the_margin(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    let least = cx
        .update_window(window, |_, window, _| {
            gargouille_ui::tokens::Width::Dock.rems().to_pixels(window.rem_size())
        })
        .unwrap();
    for (width, list) in [(900.0, false), (1100.0, false), (1500.0, true)] {
        cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(width), Pixels::from(900.0)));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(margin()).is_some(), "{width}: the margin shows");
            let column = window.find("start").bounds().size.width;
            assert!(
                column >= least,
                "{width}: the reading column is {column:?}, less than {least:?}"
            );

            assert_eq!(window.try_find("inbox-panel").is_some(), list, "{width}: the list");
        })
        .unwrap();
    }
}

/// The reading column at its least width or wider, and the margin inside the window: the page
/// as [`a_narrow_window_keeps_the_reading_column_beside_the_margin`] wants it.
fn assert_page_intact(cx: &mut TestAppContext, window: AnyWindowHandle, what: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let least = gargouille_ui::tokens::Width::Dock.rems().to_pixels(window.rem_size());
        let column = window.find("start").bounds().size.width;
        assert!(
            column >= least,
            "{what}: the reading column is {column:?}, less than {least:?}"
        );
        let margin = window.find(margin()).bounds();
        let width = window.viewport_size().width;
        assert!(
            margin.size.width > Pixels::ZERO && margin.right() <= width,
            "{what}: the margin {margin:?} is not inside the window, {width:?} wide"
        );
    })
    .unwrap();
}

/// Whether the status bar says the list is hidden for want of room.
fn says_widen(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find("status-list-hidden").is_some()
    })
    .unwrap()
}

/// Left out because the window is too narrow, the list's place is not selected in the rail. A
/// place clicked is selected, its list still left out (the page keeps its room), and the status
/// bar says why; the shortcut does the same and hides it again; widened, the list shows.
#[gpui_kit::test]
fn a_place_clicked_in_a_narrow_window_is_selected_and_the_page_keeps_its_room(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(900.0)));
    assert!(!panel_shown(cx, window, "inbox-panel"), "too narrow for the list");
    assert_eq!(
        rail_selected(cx, window),
        NO_PLACE,
        "nothing selected while it is left out"
    );
    assert!(!says_widen(cx, window), "nothing asked, nothing said");

    click(cx, window, "place-agents");
    assert!(!panel_shown(cx, window, "agents-panel"), "still no room for the list");
    assert_eq!(rail_selected(cx, window), ["place-agents"], "the place clicked");
    assert!(says_widen(cx, window), "the status bar says why the list is hidden");
    assert_page_intact(cx, window, "a place clicked");

    // The shortcut leaves it, and asks for it again.
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-b"));
    assert_eq!(rail_selected(cx, window), NO_PLACE, "the shortcut hides it");
    assert!(!says_widen(cx, window));
    cx.simulate_keystrokes(window, &format!("{SECONDARY}-b"));
    assert_eq!(rail_selected(cx, window), ["place-agents"]);
    assert!(says_widen(cx, window));
    assert_page_intact(cx, window, "the shortcut");

    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1500.0), Pixels::from(900.0)));
    assert!(panel_shown(cx, window, "agents-panel"), "widened, the list shows");
    assert_eq!(rail_selected(cx, window), ["place-agents"]);
    assert!(!says_widen(cx, window), "nothing to say once it shows");
}

/// In a narrow window with no page open, the list shows; going through places and opening an
/// item from the list leaves the list out for the page, as before anything was clicked.
#[gpui_kit::test]
fn places_clicked_in_a_narrow_window_leave_the_list_out_for_an_item(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(linked_details());
    write_agents(&dir, &[]);
    let window = open(cx, setup(&dir, &fake, SOURCES));
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(900.0)));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, "place-agents");
    assert!(panel_shown(cx, window, "agents-panel"), "no page: room for the list");
    click(cx, window, "place-inbox");
    cx.update_window(window, |_, window, cx| window.click(row_id(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| window.try_find(margin()).is_some());
    assert!(
        !panel_shown(cx, window, "inbox-panel"),
        "the list gives way to the page"
    );
    assert_eq!(rail_selected(cx, window), NO_PLACE);
    assert!(!says_widen(cx, window), "nothing was asked while it showed");
    assert_page_intact(cx, window, "an item opened");
}

#[gpui_kit::test]
fn the_margin_is_always_shown_with_no_button_to_hide_it(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1, 3])(cx);
    for tab in ["tabs-tab-0", "tabs-tab-1"] {
        click(cx, window, tab);
        wait_until(cx, window, |window, _| window.try_find(margin()).is_some());
        cx.update_window(window, |_, window, _| {
            assert!(window.try_find("margin-toggle").is_none(), "{tab}: nothing hides it");
            assert!(window.try_find("start").is_some(), "{tab}: the column beside it");
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn choosing_a_linked_item_shows_it_without_moving_the_list(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());
    let before = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (window.find(link_of(1)).bounds(), window.find(link_of(2)).bounds())
        })
        .unwrap();
    cx.update_window(window, |_, window, cx| window.click(link_of(2), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find("item-header")
            .and_then(|header| header.label().map(str::to_owned))
            == Some("acme/widget#2, Change 2, Open pull request".to_owned())
    });
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(link_of(2)).selected(), Some(true));
        assert_eq!(window.find(link_of(1)).selected(), Some(false));
        assert_eq!(
            (window.find(link_of(1)).bounds(), window.find(link_of(2)).bounds()),
            before,
            "the list does not move"
        );
        assert!(window.try_find("start").is_some(), "the column is the same");
    })
    .unwrap();
    assert_eq!(tabs(cx, window), [("acme/widget#1".to_owned(), true)], "no tab opened");
    // Its row's Open opens it in a tab of its own.
    open_from_its_row(cx, window, &link_row(2));
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#2".to_owned(), true)));
    // Back on the first: the item itself, chosen again.
    cx.update_window(window, |_, window, cx| window.click("tabs-tab-0", cx))
        .unwrap();
    cx.update_window(window, |_, window, cx| window.click(link_of(1), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        window
            .try_find("item-header")
            .and_then(|header| header.label().map(str::to_owned))
            == Some("Change 1".to_owned())
    });
}

#[gpui_kit::test]
fn tab_goes_through_the_column_then_the_linked_items_then_the_item(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_items(&[1])(cx);
    wait_until(cx, window, |window, _| window.try_find(link_of(2)).is_some());
    // The linked items are one stop: the arrows move among them.
    let order = [
        gpui_kit::ElementId::from("start-composer"),
        child("linked", "open"),
        "item-done".into(),
    ];
    tab_to(cx, window, &order[0]);
    let mut seen = vec![0];
    for _ in 0..40 {
        cx.update_window(window, |_, window, cx| window.focus_next(cx)).unwrap();
        cx.run_until_parked();
        if let Some(at) = order.iter().position(|id| focused(cx, window, id))
            && seen.last() != Some(&at)
        {
            seen.push(at);
        }
        if seen.last() == Some(&2) {
            break;
        }
    }
    assert_eq!(seen, [0, 1, 2], "the column, the linked items, the item");
}

#[gpui_kit::test]
fn an_item_the_agent_suggests_that_is_already_listed_is_listed_once(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(link_of(2)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "tool opened https://example.com/acme/widget/pull/2");
    session_starts(cx, window);
    let session = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    // The agent named it: it is offered.
    let mut offered = false;
    for _ in 0..500 {
        cx.run_until_parked();
        if links_of(cx, &workspace, session).contains(&(key(2), gargouille_model::agent::LinkState::Suggested)) {
            offered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(offered, "the agent offered it");
    let model = session_model(cx, &workspace, session);
    wait_until(cx, window, |_, cx| {
        model
            .read(cx)
            .links()
            .iter()
            .any(|link| link.item == key(2) && link.state == gargouille_model::agent::LinkState::Suggested)
    });
    let row = link_of(2);
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let rows = window
            .elements()
            .iter()
            .filter(|element| element.path().last() == Some(&row) && element.role().is_some())
            .count();
        let all: Vec<String> = window
            .elements()
            .iter()
            .filter(|element| element.path().contains(&row))
            .map(|element| format!("{:?} {:?}", element.role(), element.path().last()))
            .collect();
        assert_eq!(rows, 1, "listed once: it is linked already: {all:#?}");
    })
    .unwrap();
}

/// What the agent's turns offer is linked, or dismissed, all at once from the offer's title
/// (#884); dismissed, it does not come back.
#[gpui_kit::test]
fn what_the_agent_offers_is_linked_or_dismissed_all_at_once(cx: &mut TestAppContext) {
    use gargouille_model::agent::LinkState;
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(vec![Section::Description("Alone.".into())]);
    write_agents(&dir, &[]);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find("item-header").is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(
        cx,
        window,
        "tool opened https://example.com/acme/widget/pull/2 and https://example.com/acme/widget/pull/3",
    );
    session_starts(cx, window);
    let session = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(link_of(2)).is_some() && window.try_find(link_of(3)).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let all = window.find("linked-offered-link-all");
        assert_eq!(all.role(), Some(Role::Button));
        assert_eq!(all.label(), Some("Link all 2"));
        assert_eq!(window.find("linked-offered-dismiss-all").label(), Some("Dismiss all 2"));
    })
    .unwrap();
    click(cx, window, "linked-offered-link-all");
    wait_until(cx, window, |window, _| {
        window.try_find(child("linked-offered", "header")).is_none()
    });
    assert_eq!(
        links_of(cx, &workspace, session),
        [(key(2), LinkState::Linked), (key(3), LinkState::Linked)]
    );

    // One offered: its own Link and Dismiss, no "all" of one.
    send(
        cx,
        window,
        &workspace,
        session,
        "tool opened https://example.com/acme/widget/pull/4",
    );
    wait_until(cx, window, |window, _| window.try_find(link_of(4)).is_some());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("linked-offered-dismiss-all").is_none());
        assert!(window.try_find("linked-offered-link-all").is_none());
    })
    .unwrap();
    send(
        cx,
        window,
        &workspace,
        session,
        "tool opened https://example.com/acme/widget/pull/5 and https://example.com/acme/widget/pull/6",
    );
    wait_until(cx, window, |window, _| {
        window.try_find("linked-offered-dismiss-all").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("linked-offered-dismiss-all").label(), Some("Dismiss all 3"));
    })
    .unwrap();
    click(cx, window, "linked-offered-dismiss-all");
    wait_until(cx, window, |window, _| {
        window.try_find(child("linked-offered", "header")).is_none()
    });
    // Named again: dismissed, they do not come back.
    send(
        cx,
        window,
        &workspace,
        session,
        "tool again https://example.com/acme/widget/pull/4 https://example.com/acme/widget/pull/5",
    );
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(child("linked-offered", "header")).is_none());
    })
    .unwrap();
    assert_eq!(
        links_of(cx, &workspace, session),
        [
            (key(2), LinkState::Linked),
            (key(3), LinkState::Linked),
            (key(4), LinkState::Dismissed),
            (key(5), LinkState::Dismissed),
            (key(6), LinkState::Dismissed),
        ]
    );
}

#[gpui_kit::test]
fn the_first_message_gives_the_items_without_writing_them_in_the_bubble(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(chip_id(2)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "what does it fix?");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    let session = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    let model = session_model(cx, &workspace, session);
    let said = cx.update(|cx| format!("{:?}", model.read(cx).entries()));
    assert!(said.contains("https://example.com/acme/widget/pull/1"), "{said}");
    assert!(said.contains("https://example.com/acme/widget/pull/2"), "{said}");
    cx.update_window(window, |_, window, _| {
        let text = painted(window);
        assert!(!text.contains("Link acme/widget"), "no lines naming the links: {text}");
        // Chips, as the start showed them.
        let conversation = gpui_kit::ElementId::from("session-conversation");
        let chips = window
            .find_all_by_label("acme/widget#2")
            .into_iter()
            .filter(|chip| chip.role() == Some(Role::Label) && chip.path().contains(&conversation))
            .count();
        assert_eq!(chips, 1, "the item given, as a chip in the message");
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_head_says_where_the_agent_stands_and_no_folder_line(cx: &mut TestAppContext) {
    let (dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(chip_id(1)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "hello");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    let head = gpui_kit::ElementId::from("head");
    cx.update_window(window, |_, window, _| {
        let state = window
            .elements()
            .into_iter()
            .find(|element| element.path().last() == Some(&"session-state".into()))
            .expect("the agent's state shows");
        assert!(state.path().contains(&head), "in the head");
        assert!(window.try_find("session-place").is_none(), "no line with its folder");
        let folder = dir.0.display().to_string();
        let column: Vec<String> = gpui_kit::base::test_support::texts(window)
            .iter()
            .filter(|text| !text.path().contains(&margin()))
            .map(|text| text.text().to_owned())
            .collect();
        assert!(
            !column.iter().any(|text| text.contains(&folder)),
            "no temporary path beside the conversation: {column:?}"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_deleted_sessions_item_starts_again_with_an_empty_composer(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_items(&[1])(cx);
    wait_until(cx, window, |window, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        window.try_find(chip_id(1)).is_some() && !shell.sessions().read(cx).list().read(cx).agents().is_empty()
    });
    write_first_message(cx, window, "already sent");
    session_starts(cx, window);
    wait_until(cx, window, |window, _| painted(window).contains("Hello, world"));
    let session = cx
        .update(|cx| workspace.read(cx).shell().unwrap().read(cx).active_session())
        .unwrap();
    futures::executor::block_on(engine(cx, &workspace).delete_session(session)).unwrap();
    wait_until(cx, window, |window, _| window.try_find("start").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            field_value(window, "start-composer"),
            "",
            "the message sent is not there again"
        );
    })
    .unwrap();
}

/// An item whose details fail after its connection changed, asked with the token of before, is read
/// again.
#[gpui_kit::test]
fn details_that_fail_as_the_connection_changes_are_read_again(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::Mention)];
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    let (go_on, held) = futures::channel::oneshot::channel::<()>();
    *fake.held_details.lock().unwrap() = Some(held);
    *fake.refuse_details.lock().unwrap() = Some("the token expired".to_owned());
    let before = fake.details_read.load(Ordering::SeqCst);
    click(cx, window, row_id(1));
    wait_until(cx, window, |_, _| fake.details_read.load(Ordering::SeqCst) > before);

    *fake.refuse_details.lock().unwrap() = None;
    futures::executor::block_on(engine(cx, &workspace).token_changed("fake".into())).unwrap();
    settle(cx);
    drop(go_on);
    wait_until(cx, window, |_, cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let item = shell.bridge().read(cx).item_model(&key(1)).unwrap();
        item.read(cx).error().is_none() && item.read(cx).view().is_some_and(|view| view.sections.is_some())
    });
}
