//! The Views place (#313): each view in its own tab, a list or a board; default views per connection (#420).

use std::sync::Arc;

use gargouille::Workspace;
use gargouille_model::{Reason, Section, Timestamp};
use gargouille_source::{ConnectionConfig, Connector, FeedKind, Secrets, SourceKind};
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Pixels, Role, TestAppContext, Window};

use crate::support::{
    Fake, FakeKind, SECONDARY, SOURCES, SOURCES_WITH_BOARD, TempDir, card, child_of, click, click_labelled,
    close_settings, confirm, dialog_action, engine, entry, focused, in_margin, key, margin, open_connection, open_menu,
    open_views, open_views_of, open_workspace, painted, press, pull_request_details, row_id, said_label, setup, tab_to,
    tabs, tabs_now, type_in, view_card, view_entry, view_row, views_fake, wait_until,
};

/// Shows the open board as a list, from its menu.
fn show_as_list(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "view-menu");
    click_labelled(cx, window, "Show as a list");
}

/// The rows of the open view's list, by group: its title and the items drawn in it.
fn view_groups(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, Vec<u64>)> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let elements = window.elements();
        let headers: Vec<(gpui_kit::ElementId, String)> = elements
            .iter()
            .filter_map(|element| match element.path().last()? {
                gpui_kit::ElementId::NamedChild(group, part)
                    if part.as_ref() == "header" && group.to_string().contains("view-group-") =>
                {
                    Some(((**group).clone(), element.label()?.to_owned()))
                }
                _ => None,
            })
            .collect();
        headers
            .into_iter()
            .map(|(group, title)| {
                let rows = window
                    .find_all_by_role(Role::ListBoxOption)
                    .into_iter()
                    .filter(|row| row.path().contains(&group))
                    .filter_map(|row| {
                        let id = row.path().last()?.to_string();
                        (0..100).find(|&number| id.ends_with(&format!("view-row-{}", key(number))))
                    })
                    .collect();
                (title, rows)
            })
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_views_place_lists_the_built_in_views_then_each_connections_boards(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("views-panel").label(), Some("Views"));
        let titles: Vec<String> = ["views-group-0", "views-group-1"]
            .into_iter()
            .map(|id| {
                window
                    .find(child_of(id, "header"))
                    .label()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            titles,
            ["Built in", "fake"],
            "the built-in views, then the connection's boards"
        );
        for (slug, name, count) in [
            ("review_requests", "Review requests", Some("2")),
            ("authored", "Authored by me", Some("1")),
            ("assigned", "Assigned to me", None),
            ("board-roadmap", "Roadmap", Some("4")),
        ] {
            let entry = window.find(view_entry(slug));
            assert_eq!(entry.role(), Some(Role::Link), "{slug}");
            assert_eq!(entry.label(), Some(name), "{slug}");
            assert_eq!(
                said_label(window, (view_entry(slug), "count")).as_deref(),
                count,
                "{slug}: its count, none at zero"
            );
        }
        assert!(
            window.try_find(view_entry("board-inbox")).is_none(),
            "a notifications feed is not a board"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_view_opens_in_its_tab_in_groups_and_the_filter_narrows_it(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_views(cx);
    click(cx, window, view_entry("review_requests"));
    assert_eq!(tabs(cx, window), [("Review requests".to_owned(), true)]);
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    assert_eq!(
        view_groups(cx, window),
        [("Ready for review".to_owned(), vec![1]), ("Drafts".to_owned(), vec![3])],
        "ready first, drafts apart"
    );
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(view_entry("review_requests")).selected(), Some(true));
        assert!(window.try_find(margin()).is_none(), "nothing previewed yet");
        assert_eq!(said_label(window, "view-filter-count").as_deref(), Some("2"));
        assert!(
            window.try_find(view_row(4)).is_none(),
            "a mention is not a review request"
        );
    })
    .unwrap();
    // Chosen again: the same tab.
    click(cx, window, view_entry("review_requests"));
    assert_eq!(tabs(cx, window).len(), 1);

    type_in(cx, window, "view-filter-input", "change 3");
    assert_eq!(view_groups(cx, window), [("Drafts".to_owned(), vec![3])]);
    cx.update_window(window, |_, window, _| {
        assert_eq!(said_label(window, "view-filter-count").as_deref(), Some("1"));
    })
    .unwrap();
    type_in(cx, window, "view-filter-input", " nothing");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("view-none-match").is_some(), "it says nothing matches");
        window.click("view-filter-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.press("backspace", cx);
        // The inbox's search: qualifiers too.
        window.input("is:draft", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(view_groups(cx, window), [("Drafts".to_owned(), vec![3])]);
    type_in(cx, window, "view-filter-input", " -is:draft");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("view-none-match").is_some(), "it says nothing matches");
    })
    .unwrap();

    // The view follows the engine, as the inbox does: done, it leaves.
    cx.update_window(window, |_, window, cx| {
        window.click("view-filter-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.press("backspace", cx);
    })
    .unwrap();
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    let engine = engine(cx, &workspace);
    futures::executor::block_on(engine.mark_done(key(1), gargouille_engine::Origin::Click)).unwrap();
    wait_until(cx, window, |window, _| {
        window.try_find(view_row(1)).is_none()
            && said_label(window, (view_entry("review_requests"), "count")) == Some("1".into())
    });
    assert_eq!(view_groups(cx, window), [("Drafts".to_owned(), vec![3])]);
}

/// A row says who wrote it, why it is here and when, never its checks nor its comment count
/// (#797): those cost a read per item, kept for its page.
#[gpui_kit::test]
fn inbox_and_view_rows_say_who_wrote_it_why_it_is_here_and_when_not_its_checks_nor_comments(cx: &mut TestAppContext) {
    let fake = views_fake();
    *fake.details.lock().unwrap() = Some(pull_request_details());
    let dir = TempDir::new();
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES_WITH_BOARD));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    // Its details read (the item opened once): one check failed, another runs, 64 comments.
    futures::executor::block_on(engine(cx, &workspace).refresh_details(key(1))).unwrap();
    // Its state; why it is here, now its reviews say the review asked was given; its author;
    // where it is; when it changed. Nothing of its checks nor its comments.
    let said = "Change 1, Open, reviewed, someone, acme/widget#1, 1970-01-01 00:00 UTC";
    wait_until(cx, window, |window, _| window.find(row_id(1)).label() == Some(said));
    cx.update_window(window, |_, window, _| {
        assert_eq!(said_label(window, (row_id(1), "reason")).as_deref(), Some("reviewed"));
        let checks = gpui_kit::ElementId::Name(format!("row-{}-checks", key(1)).into());
        assert!(window.try_find(checks).is_none(), "no checks drawn");
        assert!(
            window.try_find((row_id(1), "comments")).is_none(),
            "no comment count drawn"
        );
        // Details never read: the same.
        assert_eq!(
            window.find(row_id(4)).label(),
            Some("Change 4, Open, mentioned, someone, acme/widget#4, 1970-01-01 00:00 UTC")
        );
    })
    .unwrap();

    click(cx, window, "place-views");
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(view_row(1)).label(), Some(said), "as in the inbox");
        assert!(
            window
                .find(view_row(3))
                .label()
                .is_some_and(|label| label.starts_with("Change 3, Draft, ")),
            "a draft says so"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_selected_item_is_previewed_and_start_a_session_opens_its_tab_ready(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    click(cx, window, view_row(1));
    wait_until(cx, window, |window, _| window.try_find("preview-session").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find(view_row(1)).selected(), Some(true));
        let margin = window.find(margin());
        assert_eq!(margin.role(), Some(Role::Complementary));
        assert_eq!(margin.label(), Some("Preview of acme/widget#1"));
        for id in ["preview-header", "preview-session", "preview-open", "preview-close"] {
            assert!(in_margin(window, &id.into()), "{id} in the margin");
        }
        assert!(
            window.try_find("item-done").is_none(),
            "a preview is not the item's panel"
        );
        assert!(window.try_find("margin-toggle").is_none(), "× closes it: no toggle");
    })
    .unwrap();
    // Its details: its own facts, then why the view has it.
    wait_until(cx, window, |window, _| {
        said_label(window, margin()).is_some_and(|said| said.contains("main") && said.contains("Review requested"))
    });

    click(cx, window, "preview-close");
    cx.update_window(window, |_, window, _| {
        assert!(window.try_find(margin()).is_none(), "the preview closed");
    })
    .unwrap();

    click(cx, window, view_row(1));
    wait_until(cx, window, |window, _| window.try_find("preview-session").is_some());
    click(cx, window, "preview-session");
    wait_until(cx, window, |window, _| window.try_find("start-composer").is_some());
    assert_eq!(
        tabs(cx, window),
        [
            ("Review requests".to_owned(), false),
            ("acme/widget#1".to_owned(), true)
        ],
        "the item's tab, opened"
    );
    assert!(
        focused(cx, window, &"start-composer".into()),
        "its composer is ready for the first message"
    );

    // "Open" opens its tab too, without a session.
    click(cx, window, view_entry("authored"));
    wait_until(cx, window, |window, _| window.try_find(view_row(2)).is_some());
    click(cx, window, view_row(2));
    wait_until(cx, window, |window, _| window.try_find("preview-open").is_some());
    click(cx, window, "preview-open");
    let shown = tabs(cx, window);
    assert_eq!(shown.last(), Some(&("acme/widget#2".to_owned(), true)));
}

#[gpui_kit::test]
fn a_previews_head_stays_in_the_margin_in_a_narrow_window_with_many_tabs(cx: &mut TestAppContext) {
    // A long title, a long branch, long labels (#452).
    let fake = views_fake();
    {
        let mut entries = fake.entries.lock().unwrap();
        let item = &mut entries[0].item;
        item.title = "Bump the container engine bindings and every one of their transitive dependencies \
                      to the versions the next release needs"
            .to_owned();
        item.created_at = Some(Timestamp(Timestamp::now().0 - 86_400));
        item.labels = [
            "domain/containers/inreview",
            "area/dependencies-and-supply-chain-updates",
            "kind/a-very-long-label-name-without-any-space-in-it-at-all",
        ]
        .into_iter()
        .map(|name| gargouille_model::Label {
            name: name.to_owned(),
            color: Some("0e8a16".to_owned()),
        })
        .collect();
    }
    *fake.details.lock().unwrap() = Some(vec![Section::Facts(vec![
        gargouille_model::Fact {
            label: "head".into(),
            value: "dependabot/npm_and_yarn/packages/renderer/containers-engine-bindings-12.3.4".into(),
            branch: Some(gargouille_model::Branch::Head),
        },
        gargouille_model::Fact {
            label: "base".into(),
            value: "main".into(),
            branch: Some(gargouille_model::Branch::Base),
        },
    ])]);
    let (_dir, window, _, _) = open_views_of(cx, fake);
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(700.0)));
    // Several tabs open.
    for view in ["authored", "board-roadmap", "assigned", "review_requests"] {
        click(cx, window, view_entry(view));
    }
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    click(cx, window, view_row(1));
    wait_until(cx, window, |window, _| {
        said_label(window, "item-byline").is_some_and(|said| said.contains("containers-engine-bindings"))
            && window.try_find("preview-session").is_some()
    });
    cx.update_window(window, |_, window, _| {
        let margin = window.find(margin()).bounds();
        assert!(
            margin.right() <= window.viewport_size().width,
            "the margin ({margin:?}) is in the window ({:?})",
            window.viewport_size()
        );
        let head = gpui_kit::ElementId::from("preview-head");
        let within = |bounds: gpui_kit::Bounds<gpui_kit::Pixels>| {
            bounds.left() >= margin.left() - Pixels::from(0.5) && bounds.right() <= margin.right() + Pixels::from(0.5)
        };
        // A label's name longer than the line is clipped by its chip, which stays in: the chip
        // has no ellipsis yet (#461).
        let label_names: Vec<gpui_kit::ElementId> = (0_usize..3)
            .map(|at| gpui_kit::ElementId::from((gpui_kit::ElementId::from(("item-label", at)), "name")))
            .collect();
        let checked =
            |path: &[gpui_kit::ElementId]| path.contains(&head) && !label_names.iter().any(|name| path.contains(name));
        let mut out = Vec::new();
        let mut seen = 0;
        for element in window.elements() {
            if checked(element.path()) {
                seen += 1;
                if !within(element.bounds()) {
                    out.push(format!("{:?} {:?}", element.path().last(), element.bounds()));
                }
            }
        }
        for text in gpui_kit::base::test_support::texts(window) {
            if checked(text.path()) {
                seen += 1;
                if !within(text.bounds()) {
                    out.push(format!("{:?} {:?}", text.text(), text.bounds()));
                }
            }
        }
        assert!(out.is_empty(), "out of the margin ({margin:?}): {out:#?}");
        assert!(seen > 10, "the head's parts were found");
        for id in ["item-byline", "preview-session", "preview-open", "preview-close"] {
            assert!(within(window.find(id).bounds()), "{id} in the margin");
        }
        // The dot and the time stay together: the dot never starts a line alone.
        assert_eq!(
            window.find("item-byline-dot").bounds().top(),
            window.find("item-created").bounds().top(),
            "the dot is on the time's line"
        );
        for at in 0_usize..3 {
            assert!(
                within(window.find(gpui_kit::ElementId::from(("item-label", at))).bounds()),
                "label {at} in the margin"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_board_cards_long_label_stays_in_its_card(cx: &mut TestAppContext) {
    // A label longer than a column is wide (#452).
    let fake = views_fake();
    fake.boards.lock().unwrap().get_mut("roadmap").unwrap()[0].item.labels = [
        "kind/a-very-long-label-name-without-any-space-in-it-at-all-not-even-one",
        "domain/containers/inreview",
    ]
    .into_iter()
    .map(|name| gargouille_model::Label {
        name: name.to_owned(),
        color: Some("0e8a16".to_owned()),
    })
    .collect();
    let (_dir, window, _, _) = open_views_of(cx, fake);
    cx.simulate_window_resize(window, gpui_kit::size(Pixels::from(1000.0), Pixels::from(700.0)));
    click(cx, window, view_entry("board-roadmap"));
    let label = |at: usize| gpui_kit::ElementId::Name(format!("view-card-{}-label-{at}", key(10)).into());
    wait_until(cx, window, |window, _| window.try_find(label(1)).is_some());
    cx.update_window(window, |_, window, _| {
        let card = window.find(view_card(10)).bounds();
        for at in 0..2 {
            let chip = window.find(label(at)).bounds();
            assert!(
                chip.left() >= card.left() && chip.right() <= card.right(),
                "label {at} ({chip:?}) in its card ({card:?})"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_board_view_shows_the_boards_columns_and_shows_as_a_list(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    click(cx, window, view_entry("board-roadmap"));
    assert_eq!(tabs(cx, window), [("Roadmap".to_owned(), true)]);
    wait_until(cx, window, |window, _| window.try_find(view_card(10)).is_some());
    cx.update_window(window, |_, window, _| {
        let titles: Vec<Option<String>> = ["view-column-status-Up next-title", "view-column-status-Shipped-title"]
            .into_iter()
            .map(|id| said_label(window, id))
            .collect();
        assert_eq!(
            titles,
            [Some("Up next".to_owned()), Some("Shipped".to_owned())],
            "in the board's order"
        );
        let column = |number: u64| {
            let card = window.find(view_card(number));
            [
                "view-column-status-Up next",
                "view-column-status-Shipped",
                "view-column-none",
            ]
            .into_iter()
            .find(|id| card.path().contains(&gpui_kit::ElementId::from(*id)))
        };
        assert_eq!(
            (column(10), column(13), column(11)),
            (
                Some("view-column-status-Up next"),
                Some("view-column-status-Up next"),
                Some("view-column-status-Shipped")
            )
        );
        assert!(
            window.try_find(view_card(12)).is_none(),
            "a card with no column is not drawn"
        );
        assert_eq!(window.find("view-column-none").label(), Some("No status"));
        assert!(said_label(window, "view-column-none").is_some_and(|said| said.contains("No status")));
        assert_eq!(said_label(window, "view-column-none-count").as_deref(), Some("1"));
        assert_eq!(said_label(window, "view-filter-count").as_deref(), Some("4"));
        assert_eq!(
            window.find("view-column-status-Up next-cards").role(),
            Some(Role::ListBox)
        );
    })
    .unwrap();

    // A card chosen is previewed, with its column.
    click(cx, window, view_card(11));
    wait_until(cx, window, |window, _| {
        window.try_find("preview-session").is_some()
            && said_label(window, margin()).is_some_and(|said| said.contains("Shipped"))
    });

    // Shown as a list: its columns are the groups.
    click(cx, window, "view-menu");
    let item = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .elements()
                .into_iter()
                .find(|element| element.label() == Some("Show as a list"))
                .and_then(|element| element.path().last().cloned())
        })
        .unwrap()
        .expect("the menu offers the list");
    click(cx, window, item);
    wait_until(cx, window, |window, _| window.try_find(view_row(12)).is_some());
    assert_eq!(
        view_groups(cx, window),
        [
            ("Up next".to_owned(), vec![10, 13]),
            ("Shipped".to_owned(), vec![11]),
            ("No status".to_owned(), vec![12])
        ]
    );
}

#[gpui_kit::test]
fn the_keyboard_moves_through_the_views_and_a_boards_cards(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    tab_to(cx, window, &"views-list".into());
    press(cx, window, "down");
    assert_eq!(
        tabs(cx, window),
        [("Review requests".to_owned(), true)],
        "the first view opens"
    );
    press(cx, window, "end");
    assert_eq!(tabs(cx, window).last(), Some(&("Roadmap".to_owned(), true)));
    wait_until(cx, window, |window, _| window.try_find(view_card(10)).is_some());
    tab_to(cx, window, &"view-column-status-Up next-cards".into());
    press(cx, window, "down");
    wait_until(cx, window, |window, _| window.try_find("preview-session").is_some());
    cx.update_window(window, |_, window, _| {
        assert!(said_label(window, "preview-header").is_some_and(|said| said.contains("Change 10")));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_columns_state_stays_with_it_when_the_filter_changes_its_place(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    click(cx, window, view_entry("board-roadmap"));
    wait_until(cx, window, |window, _| window.try_find(view_card(10)).is_some());
    show_as_list(cx, window);
    wait_until(cx, window, |window, _| window.try_find(view_row(12)).is_some());
    // "Up next" folded: the first group.
    click(cx, window, child_of("view-group-status-Up next", "header"));
    assert_eq!(
        view_groups(cx, window),
        [
            ("Up next".to_owned(), vec![]),
            ("Shipped".to_owned(), vec![11]),
            ("No status".to_owned(), vec![12])
        ]
    );
    // Only Shipped passes: it is first now, and stays open.
    type_in(cx, window, "view-filter-input", "change 11");
    assert_eq!(view_groups(cx, window), [("Shipped".to_owned(), vec![11])]);
}

/// A board whose "Up next" holds 25 cards (20 to 44).
fn long_board_fake() -> Arc<Fake> {
    let fake = views_fake();
    let cards = (0..25)
        .map(|at| card(20 + at, Some("Up next"), u32::try_from(at).unwrap()))
        .collect();
    fake.boards.lock().unwrap().insert("roadmap".into(), cards);
    fake
}

#[gpui_kit::test]
fn a_board_and_its_list_each_draw_their_own_page(cx: &mut TestAppContext) {
    let (_dir, window, _, _fake) = open_views_of(cx, long_board_fake());
    click(cx, window, view_entry("board-roadmap"));
    wait_until(cx, window, |window, _| window.try_find(view_card(20)).is_some());
    let drawn = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            (20..45)
                .filter(|&number| window.try_find(view_card(number)).is_some())
                .count()
        })
        .unwrap()
    };
    assert_eq!(drawn(cx), 10, "a column draws its first cards");
    click_labelled(cx, window, "15 more");
    assert_eq!(drawn(cx), 20);
    // As a list, a group has its own page, all 25, of which the list draws those in view.
    show_as_list(cx, window);
    wait_until(cx, window, |window, _| window.try_find(view_row(20)).is_some());
    let groups = view_groups(cx, window);
    assert_eq!(groups.len(), 1);
    let shown = &groups[0].1;
    assert!(!shown.is_empty() && shown.len() <= 25, "{groups:?}");
    assert_eq!(*shown, (20..20 + shown.len() as u64).collect::<Vec<_>>(), "{groups:?}");
    let more = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Button)
                .iter()
                .any(|button| button.label().is_some_and(|label| label.ends_with("more")))
        })
        .unwrap();
    assert!(!more, "no page left to show");
}

#[gpui_kit::test]
fn the_preview_follows_its_card_to_another_column(cx: &mut TestAppContext) {
    let (_dir, window, workspace, fake) = open_views_of(cx, views_fake());
    click(cx, window, view_entry("board-roadmap"));
    wait_until(cx, window, |window, _| window.try_find(view_card(11)).is_some());
    click(cx, window, view_card(11));
    wait_until(cx, window, |window, _| {
        said_label(window, margin()).is_some_and(|said| said.contains("Shipped"))
    });
    fake.boards.lock().unwrap().insert(
        "roadmap".into(),
        vec![
            card(10, Some("Up next"), 0),
            card(11, Some("Up next"), 1),
            card(12, None, 2),
            card(13, Some("Up next"), 3),
        ],
    );
    futures::executor::block_on(engine(cx, &workspace).sync_once()).unwrap();
    wait_until(cx, window, |window, _| {
        said_label(window, margin()).is_some_and(|said| said.contains("Up next") && !said.contains("Shipped"))
    });
}

#[gpui_kit::test]
fn a_rows_menu_opens_its_item_in_its_tab(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    click(cx, window, view_entry("authored"));
    wait_until(cx, window, |window, _| window.try_find(view_row(2)).is_some());
    cx.update_window(window, |_, window, cx| window.right_click(view_row(2), cx))
        .unwrap();
    wait_until(cx, window, |window, _| {
        open_menu(window).iter().any(|item| item == "Open")
    });
    cx.update_window(window, |_, window, cx| {
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| item.label() == Some("Open"))
            .unwrap();
        window.click(item.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    assert_eq!(tabs(cx, window).last(), Some(&("acme/widget#2".to_owned(), true)));
}

/// The entry of view `id` of the user's in the Views place's list.
fn saved_view_entry(cx: &mut TestAppContext, window: AnyWindowHandle, name: &str) -> gpui_kit::ElementId {
    let mut found = None;
    wait_until(cx, window, |window, _| {
        found = window
            .elements()
            .into_iter()
            .find(|element| {
                element.label() == Some(name)
                    && element
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().contains("view-saved-"))
            })
            .and_then(|element| element.path().last().cloned());
        found.is_some()
    });
    found.unwrap()
}

/// The title of the Views place's group at `index`.
fn views_group_title(window: &Window, index: usize) -> Option<String> {
    window
        .try_find(child_of(&format!("views-group-{index}"), "header"))
        .and_then(|header| header.label().map(str::to_owned))
}

/// The filters the dialog shows set, as tags.
fn filters_said(window: &Window) -> Vec<String> {
    [
        "source",
        "container",
        "type",
        "state",
        "author",
        "bot",
        "label",
        "reason",
        "care",
        "column",
    ]
    .into_iter()
    .filter_map(|kind| {
        window
            .try_find(gpui_kit::ElementId::Name(format!("view-form-tag-{kind}").into()))
            .and_then(|tag| tag.label().map(str::to_owned))
    })
    .collect()
}

/// Chooses `value` in the filter menu's submenu `filter`, opened from the dialog's Filter.
fn choose_filter(cx: &mut TestAppContext, window: AnyWindowHandle, filter: &str, value: &str) {
    click(cx, window, "view-form-filter");
    click_labelled(cx, window, filter);
    let submenu = gpui_kit::ElementId::from("submenu");
    let mut found = None;
    wait_until(cx, window, |window, _| {
        found = window
            .elements()
            .into_iter()
            .find(|element| {
                element.label() == Some(value)
                    && element.role() == Some(Role::MenuItem)
                    && element.path().contains(&submenu)
            })
            .and_then(|element| element.path().last().cloned());
        found.is_some()
    });
    cx.update_window(window, |_, window, cx| {
        window.within("submenu").click(found.unwrap(), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Makes "Asked of me": the inbox feed's reviews asked, from the dialog.
fn make_asked_of_me(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "new-view");
    wait_until(cx, window, |window, _| {
        window.try_find("view-form-name-input").is_some()
    });
    type_in(cx, window, "view-form-name-input", "Asked of me");
    click(cx, window, "view-form-feed-inbox");
    choose_filter(cx, window, "Why it came", "Review requested");
    wait_until(cx, window, |window, _| {
        filters_said(window)
            .iter()
            .any(|said| said.contains("Review requested"))
            && said_label(window, "view-form-preview").is_some_and(|said| said.starts_with("2 items now"))
    });
    click(cx, window, dialog_action(1));
}

#[gpui_kit::test]
fn a_view_is_made_in_a_dialog_of_feeds_filters_grouping_and_display(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    click(cx, window, "new-view");
    wait_until(cx, window, |window, _| {
        window.try_find("view-form-name-input").is_some()
    });
    cx.update_window(window, |_, window, _| {
        for (id, label) in [
            ("view-form-name-input", "Name"),
            ("view-form-feed-inbox", "fake · Notifications"),
            ("view-form-feed-roadmap", "fake · Roadmap"),
            ("view-form-filter", "Filter"),
            ("view-form-group-select", "Group by"),
            ("view-form-show-list", "List"),
            ("view-form-show-board", "Board"),
            ("view-form-place-select", "In"),
        ] {
            assert_eq!(window.find(id).label(), Some(label), "{id}");
        }
        assert_eq!(
            window.find("view-form-show-board").disabled(),
            Some(true),
            "a board needs a board feed"
        );
        assert!(
            said_label(window, "view-form-preview").is_some_and(|said| said.contains("Board needs a board feed")),
            "and says so"
        );
    })
    .unwrap();
    // Nothing named: not made.
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| {
        said_label(window, "view-form-name").is_some_and(|said| said.contains("Name the view"))
    });
    // A board feed checked: it can show as a board.
    click(cx, window, "view-form-feed-roadmap");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(window.find("view-form-show-board").disabled(), Some(true));
    })
    .unwrap();
    click(cx, window, "view-form-feed-roadmap");
    click(cx, window, dialog_action(0));

    make_asked_of_me(cx, window);
    // Made: listed in its group after the built-in ones, and open in its tab.
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    assert_eq!(tabs(cx, window), [("Asked of me".to_owned(), true)]);
    assert_eq!(
        view_groups(cx, window),
        [("Open".to_owned(), vec![1]), ("Drafts".to_owned(), vec![3])],
        "by state, as chosen"
    );
    let entry = saved_view_entry(cx, window, "Asked of me");
    cx.update_window(window, |_, window, _| {
        assert_eq!(views_group_title(window, 1).as_deref(), Some("My views"));
        assert_eq!(window.find(entry.clone()).selected(), Some(true));
        let head: String = (0..4)
            .filter_map(|part| said_label(window, gpui_kit::ElementId::Name(format!("head-part-{part}").into())))
            .collect::<Vec<_>>()
            .join(" · ");
        for said in ["Notifications", "Review requested", "By state"] {
            assert!(head.contains(said), "its head says {said:?}: {head}");
        }
    })
    .unwrap();
    wait_until(cx, window, |window, _| {
        said_label(window, (entry.clone(), "count")).as_deref() == Some("2")
    });
}

#[gpui_kit::test]
fn a_view_is_edited_renamed_duplicated_and_deleted_from_its_menu(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    make_asked_of_me(cx, window);
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());

    // Edited: the same dialog, filled in; renamed, its filter taken off.
    click(cx, window, "view-menu");
    click_labelled(cx, window, "Edit view…");
    wait_until(cx, window, |window, _| {
        filters_said(window)
            .iter()
            .any(|said| said.contains("Review requested"))
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("view-form-name-input", cx);
        window.press(&format!("{SECONDARY}-a"), cx);
        window.press("backspace", cx);
        window.input("Reviews", cx);
    })
    .unwrap();
    cx.run_until_parked();
    choose_filter(cx, window, "Why it came", "Review requested");
    wait_until(cx, window, |window, _| {
        said_label(window, "view-form-preview").is_some_and(|said| said.starts_with("4 items now"))
    });
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find(view_row(4)).is_some());
    assert_eq!(tabs(cx, window), [("Reviews".to_owned(), true)]);
    assert_eq!(
        view_groups(cx, window),
        [("Open".to_owned(), vec![4, 2, 1]), ("Drafts".to_owned(), vec![3])]
    );
    saved_view_entry(cx, window, "Reviews");

    // Duplicated: a new view, the same filled in, named apart.
    click(cx, window, "view-menu");
    click_labelled(cx, window, "Duplicate");
    wait_until(cx, window, |window, _| {
        window.try_find("view-form-name-input").is_some()
    });
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| tabs_now(window).len() == 2);
    assert_eq!(tabs(cx, window).last(), Some(&("Reviews (copy)".to_owned(), true)));
    saved_view_entry(cx, window, "Reviews (copy)");

    // Deleted, once confirmed: gone from the list, with its tab.
    click(cx, window, "view-menu");
    click_labelled(cx, window, "Delete view…");
    confirm(cx, window);
    wait_until(cx, window, |window, _| tabs_now(window).len() == 1);
    assert_eq!(tabs(cx, window), [("Reviews".to_owned(), true)]);
    cx.update_window(window, |_, window, _| {
        assert!(!painted(window).contains("Reviews (copy)"), "no longer listed");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_built_in_view_is_duplicated_but_not_edited(cx: &mut TestAppContext) {
    let (_dir, window, _) = open_views(cx);
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    click(cx, window, "view-menu");
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let labels: Vec<String> = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect();
        assert!(labels.contains(&"Duplicate".to_owned()), "{labels:?}");
        assert!(
            !labels
                .iter()
                .any(|label| label.starts_with("Edit") || label.starts_with("Delete")),
            "{labels:?}"
        );
    })
    .unwrap();
    click_labelled(cx, window, "Duplicate");
    wait_until(cx, window, |window, _| {
        filters_said(window)
            .iter()
            .any(|said| said.contains("Review requested"))
            && said_label(window, "view-form-preview").is_some_and(|said| said.starts_with("2 items now"))
    });
    cx.update_window(window, |_, window, _| {
        assert!(
            filters_said(window)
                .iter()
                .any(|said| said == "State: Open or Draft or Unknown"),
            "the states the built-in view keeps, a state not known yet too: {:?}",
            filters_said(window)
        );
    })
    .unwrap();
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| tabs_now(window).len() == 2);
    assert_eq!(
        tabs(cx, window).last(),
        Some(&("Review requests (copy)".to_owned(), true))
    );
}

/// Makes view `definition` straight through the engine, and opens it from the list.
fn saved_and_opened(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &gpui_kit::Entity<Workspace>,
    definition: gargouille_engine::ViewDefinition,
) {
    let name = definition.name.clone();
    let engine = engine(cx, workspace);
    futures::executor::block_on(engine.add_view(definition)).unwrap();
    let entry = saved_view_entry(cx, window, &name);
    click(cx, window, entry);
}

fn definition(name: &str, query: gargouille_engine::ViewQuery) -> gargouille_engine::ViewDefinition {
    gargouille_engine::ViewDefinition {
        name: name.into(),
        place: "Work".into(),
        query,
        group_by: gargouille_engine::GroupBy::State,
        display: gargouille_engine::Display::List,
    }
}

#[gpui_kit::test]
fn a_view_whose_feeds_were_removed_says_so_and_its_dialog_lets_them_go(cx: &mut TestAppContext) {
    let (_dir, window, workspace) = open_views(cx);
    // Its feed was removed from the connection since it was made.
    saved_and_opened(
        cx,
        window,
        &workspace,
        definition(
            "Old feed",
            gargouille_engine::ViewQuery {
                feeds: vec!["gone".into()],
                ..gargouille_engine::ViewQuery::default()
            },
        ),
    );
    wait_until(cx, window, |window, _| window.try_find("view-feeds-gone").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("view-feeds-gone").label(),
            Some("Its feeds were removed"),
            "it says why it keeps nothing"
        );
        let head = said_label(window, "head-part-0").unwrap_or_default();
        assert!(head.contains("Its feeds were removed"), "its head too: {head}");
        assert!(window.try_find(view_row(1)).is_none());
    })
    .unwrap();

    // Edited: the feed removed is shown checked, and unchecked: every feed.
    click(cx, window, "view-menu");
    click_labelled(cx, window, "Edit view…");
    wait_until(cx, window, |window, _| window.try_find("view-form-feed-gone").is_some());
    cx.update_window(window, |_, window, _| {
        let gone = window.find("view-form-feed-gone");
        assert_eq!(gone.label(), Some("gone · removed"));
        assert_eq!(gone.checked(), Some(true));
    })
    .unwrap();
    click(cx, window, "view-form-feed-gone");
    click(cx, window, dialog_action(1));
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
}

/// `fake` with labels: 1 is a bug of the UI, 3 a bug.
fn labelled_fake() -> Arc<Fake> {
    let fake = views_fake();
    {
        let mut entries = fake.entries.lock().unwrap();
        let label = |name: &str| gargouille_model::Label {
            name: name.into(),
            color: None,
        };
        entries[0].item.labels = vec![label("bug"), label("ui")];
        entries[2].item.labels = vec![label("bug")];
    }
    fake
}

#[gpui_kit::test]
fn a_view_by_label_shows_an_item_in_each_label_selected_where_it_was_chosen(cx: &mut TestAppContext) {
    let (_dir, window, workspace, _) = open_views_of(cx, labelled_fake());
    saved_and_opened(
        cx,
        window,
        &workspace,
        gargouille_engine::ViewDefinition {
            group_by: gargouille_engine::GroupBy::Label,
            ..definition(
                "By label",
                gargouille_engine::ViewQuery {
                    feeds: vec!["inbox".into()],
                    ..gargouille_engine::ViewQuery::default()
                },
            )
        },
    );
    wait_until(cx, window, |window, _| window.try_find(view_row(3)).is_some());
    assert_eq!(
        view_groups(cx, window),
        [
            ("bug".to_owned(), vec![3, 1]),
            ("ui".to_owned(), vec![1]),
            ("No label".to_owned(), vec![4, 2])
        ],
        "in each of its labels; none last"
    );
    // Chosen under "ui": that copy is the one selected.
    let copies = |cx: &mut TestAppContext| -> Vec<(bool, bool)> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_role(Role::ListBoxOption)
                .into_iter()
                .filter(|row| row.path().last() == Some(&view_row(1)))
                .map(|row| {
                    let under_ui = row
                        .path()
                        .iter()
                        .any(|id| id.to_string().contains("view-group-label-ui"));
                    (under_ui, row.selected() == Some(true))
                })
                .collect()
        })
        .unwrap()
    };
    // Down from the first row: 3, then 1 under "bug", then 1 under "ui".
    tab_to(cx, window, &"view-list".into());
    for _ in 0..3 {
        press(cx, window, "down");
    }
    let mut said = copies(cx);
    said.sort_unstable();
    assert_eq!(said, [(false, false), (true, true)], "only the copy reached");
    // On from there, not from its other copy: down to "No label", up back to "ui".
    press(cx, window, "down");
    press(cx, window, "up");
    let mut said = copies(cx);
    said.sort_unstable();
    assert_eq!(said, [(false, false), (true, true)], "back where it was");
    // Chosen under "bug" by a click: that copy.
    click(cx, window, view_row(3));
    press(cx, window, "down");
    let mut said = copies(cx);
    said.sort_unstable();
    assert_eq!(said, [(false, true), (true, false)], "the copy under bug");
}

#[gpui_kit::test]
fn a_view_groups_its_items_each_way_in_that_ways_order(cx: &mut TestAppContext) {
    use gargouille_engine::GroupBy;
    let (_dir, window, workspace, _) = open_views_of(cx, labelled_fake());
    saved_and_opened(
        cx,
        window,
        &workspace,
        definition(
            "Ways",
            gargouille_engine::ViewQuery {
                feeds: vec!["inbox".into()],
                ..gargouille_engine::ViewQuery::default()
            },
        ),
    );
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    let engine = engine(cx, &workspace);
    let id = futures::executor::block_on(engine.views())
        .unwrap()
        .into_iter()
        .find_map(|view| match view.id {
            gargouille_engine::ViewId::Saved(id) => Some(id),
            _ => None,
        })
        .unwrap();
    // Grouped `by`: the groups' titles, once `holds` says they are drawn.
    let grouped = |cx: &mut TestAppContext, by: GroupBy, holds: &dyn Fn(&[String]) -> bool| {
        let edited = gargouille_engine::ViewDefinition {
            group_by: by,
            ..definition(
                "Ways",
                gargouille_engine::ViewQuery {
                    feeds: vec!["inbox".into()],
                    ..gargouille_engine::ViewQuery::default()
                },
            )
        };
        assert!(futures::executor::block_on(engine.edit_view(id, edited)).unwrap());
        let mut last = Vec::new();
        for _ in 0..300 {
            cx.run_until_parked();
            last = view_groups(cx, window).into_iter().map(|(title, _)| title).collect();
            if holds(&last) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("grouped by {by:?}: {last:?}");
    };
    grouped(cx, GroupBy::Container, &|titles| titles == ["acme/widget"]);
    grouped(cx, GroupBy::State, &|titles| titles == ["Open", "Drafts"]);
    grouped(cx, GroupBy::Author, &|titles| {
        titles.first().map(String::as_str) == Some("Yours") && titles.len() == 2
    });
    let order = ["Needs you", "Later", "Dismissed"];
    grouped(cx, GroupBy::Care, &|titles| {
        let ranks: Option<Vec<usize>> = titles
            .iter()
            .map(|title| order.iter().position(|known| known == title))
            .collect();
        ranks.is_some_and(|ranks| !ranks.is_empty() && ranks.is_sorted())
    });
    grouped(cx, GroupBy::Reason, &|titles| {
        titles.iter().any(|title| title == "Review requested")
    });
    grouped(cx, GroupBy::Label, &|titles| titles == ["bug", "ui", "No label"]);
}

/// What a view row's menu offers: the inbox's moves only for an item the inbox holds (#418).
#[gpui_kit::test]
fn a_view_row_of_an_item_no_event_brings_offers_no_inbox_move(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (window, _) = open_workspace(cx, setup(&dir, &views_fake(), SOURCES_WITH_BOARD));
    // The inbox holds what the notifications brought.
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, "place-views");
    let menu_of = |cx: &mut TestAppContext, number: u64| {
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
            window.right_click(view_row(number), cx);
        })
        .unwrap();
        wait_until(cx, window, |window, _| {
            open_menu(window).iter().any(|item| item == "Mark done")
        });
        cx.update_window(window, |_, window, _| open_menu(window)).unwrap()
    };
    click(cx, window, view_entry("review_requests"));
    wait_until(cx, window, |window, _| window.try_find(view_row(1)).is_some());
    assert_eq!(
        menu_of(cx, 1),
        ["Open", "Open in the browser", "Copy link", "Move to Later", "Mark done"],
        "in the inbox through its notification"
    );

    click(cx, window, view_entry("board-roadmap"));
    show_as_list(cx, window);
    wait_until(cx, window, |window, _| window.try_find(view_row(10)).is_some());
    assert_eq!(
        menu_of(cx, 10),
        ["Open", "Open in the browser", "Copy link", "Mark done"],
        "only on the board: in no inbox group"
    );
}

/// The fake kind with a search feed and two default views read through it.
struct WithDefaultViews(FakeKind);

impl SourceKind for WithDefaultViews {
    fn identity(&self) -> gargouille_model::SourceIdentity {
        self.0.identity()
    }

    fn id(&self) -> &'static str {
        "fake"
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        &[
            FeedKind {
                id: "notifications",
                label: "Notifications",
                board: false,
                event: true,
                experimental: None,
            },
            FeedKind {
                id: "search",
                label: "A search",
                board: false,
                event: false,
                experimental: None,
            },
        ]
    }

    fn default_views(&self) -> &'static [gargouille_source::DefaultView] {
        &[
            gargouille_source::DefaultView {
                id: "mine",
                name: "My changes",
                feed: "search",
                options: &[],
            },
            gargouille_source::DefaultView {
                id: "reviews",
                name: "To review",
                feed: "search",
                options: &[],
            },
        ]
    }

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        self.0.connect(connection, secrets)
    }
}

/// The names of the views listed under the connection, in order.
fn connection_views(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter(|entry| entry.path().iter().any(|id| id.to_string().contains("views-group-1")))
        .filter_map(|entry| entry.label().map(str::to_owned))
        .collect()
}

#[gpui_kit::test]
fn a_connections_default_views_are_listed_hidden_from_their_menu_and_shown_again_in_settings(cx: &mut TestAppContext) {
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    fake.boards
        .lock()
        .unwrap()
        .insert("fake/reviews".into(), vec![entry(5, Reason::ReviewRequested)]);
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, &SOURCES.replace("auth = \"none\"\n", "")))
        .ok()
        .unwrap();
    setup.kinds = vec![Arc::new(WithDefaultViews(FakeKind(Arc::clone(&fake))))];
    let sources = setup.sources.clone();
    let (window, _) = open_workspace(cx, Arc::new(setup));
    click(cx, window, "place-views");
    wait_until(cx, window, |window, _| {
        connection_views(window) == ["My changes", "To review"]
    });
    wait_until(cx, window, |window, _| {
        said_label(window, (view_entry("list-fake/reviews"), "count")) == Some("1".into())
    });

    // Hidden from its own menu.
    click(cx, window, view_entry("list-fake/reviews"));
    click(cx, window, "view-menu");
    click_labelled(cx, window, "Hide this view");
    wait_until(cx, window, |_, _| {
        std::fs::read_to_string(&sources)
            .unwrap()
            .contains("hidden_views = [\"reviews\"]")
    });
    wait_until(cx, window, |window, _| window.try_find("place-views").is_some());
    click(cx, window, "place-views");
    wait_until(cx, window, |window, _| connection_views(window) == ["My changes"]);

    // Shown again from the connection's settings.
    click(cx, window, "open-settings");
    open_connection(cx, window, "fake");
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("default-view-mine").checked(), Some(true));
        assert_eq!(window.find("default-view-reviews").checked(), Some(false));
        assert_eq!(window.find("default-view-reviews").label(), Some("To review"));
    })
    .unwrap();
    click(cx, window, "default-view-reviews");
    wait_until(cx, window, |_, _| {
        !std::fs::read_to_string(&sources).unwrap().contains("hidden_views")
    });
    close_settings(cx, window);
    click(cx, window, "place-views");
    wait_until(cx, window, |window, _| {
        connection_views(window) == ["My changes", "To review"]
    });
}

/// Hiding a view whose setting cannot be written keeps its tab, and says why.
#[cfg(unix)]
#[gpui_kit::test]
fn a_view_that_cannot_be_hidden_keeps_its_tab(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, fake) = (TempDir::new(), Arc::new(Fake::default()));
    let mut setup = Arc::try_unwrap(setup(&dir, &fake, &SOURCES.replace("auth = \"none\"\n", "")))
        .ok()
        .unwrap();
    setup.kinds = vec![Arc::new(WithDefaultViews(FakeKind(Arc::clone(&fake))))];
    let sources = setup.sources.clone();
    let folder = sources.parent().unwrap().to_owned();
    let (window, _) = open_workspace(cx, Arc::new(setup));
    click(cx, window, "place-views");
    wait_until(cx, window, |window, _| {
        connection_views(window) == ["My changes", "To review"]
    });
    click(cx, window, view_entry("list-fake/reviews"));
    assert_eq!(tabs(cx, window), [("To review".to_owned(), true)]);

    // `sources.toml` cannot be replaced: its folder is read-only.
    let before = std::fs::read_to_string(&sources).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = std::fs::write(folder.join("probe"), "").is_ok();
    if !writable {
        click(cx, window, "view-menu");
        click_labelled(cx, window, "Hide this view");
        cx.run_until_parked();
    }
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        // Run as root: nothing is read-only.
        return;
    }
    assert_eq!(std::fs::read_to_string(&sources).unwrap(), before, "nothing written");
    assert_eq!(tabs(cx, window), [("To review".to_owned(), true)], "its tab stays");
}
