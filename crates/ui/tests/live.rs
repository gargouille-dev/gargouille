//! Items shown in text follow their entity: a change redraws every view showing the item. One
//! named by a link says what the link points at, and what follows it is given that link.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gargouille_model::{ItemKey, ItemLink, ItemState, ItemType, LinkTarget};
use gargouille_ui::live::{Directory, ItemDirectory, ItemSnapshot, ReferenceResolver, References, ShownLink};
use gargouille_ui::{ItemCard, ItemChip, Markdown, Menu, MenuItem, StackedProgress, StackedStatus, samples};
use gpui_kit::base::{TextSelection, TextSelectionLayer};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    App, Context, Entity, Modifiers, MouseButton, Role, TestAppContext, VisualTestContext, Window, div, point, px,
};

/// One item, `acme/infra!88`; what was opened.
struct OneItem(Entity<ItemSnapshot>, Rc<RefCell<Vec<ItemKey>>>);

impl ItemDirectory for OneItem {
    fn item(&self, key: &ItemKey, cx: &mut App) -> Option<Entity<ItemSnapshot>> {
        (self.0.read(cx).key == *key).then(|| self.0.clone())
    }

    fn open(&self, key: &ItemKey, _: Option<&ItemLink>, _: &mut Window, _: &mut App) {
        self.1.borrow_mut().push(key.clone());
    }

    fn menu(&self, _: &ItemKey, _: Option<&ItemLink>, _: &mut Window, _: &mut App) -> Menu {
        Menu::new()
    }
}

/// Finds `!88`.
struct FindsBang88(ItemKey);

impl ReferenceResolver for FindsBang88 {
    fn find(&self, text: &str, _: Option<&gargouille_model::Container>) -> Vec<(Range<usize>, ItemKey)> {
        text.match_indices("!88")
            .map(|(start, _)| (start..start + 3, self.0.clone()))
            .collect()
    }
}

/// A description naming the item; counts its renders.
#[derive(Default)]
struct Description {
    renders: usize,
}

impl Render for Description {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        div().size_full().child(Markdown::new("description", "Waits for !88."))
    }
}

fn chip_labels(window: &mut Window) -> Vec<String> {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter_map(|node| node.label().map(str::to_owned))
        .collect()
}

#[gpui_kit::test]
fn a_merge_seen_by_the_directory_changes_the_text_that_names_the_item(cx: &mut TestAppContext) {
    let key = ItemKey::change("gitlab", "gitlab.com", "acme/infra", 88);
    let item = cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
        let item = cx.new(|_| ItemSnapshot {
            key: key.clone(),
            item_type: ItemType::MergeRequest,
            state: ItemState::Open,
            title: "Add the 1.3 release files".into(),
            reference: "acme/infra!88".into(),
            state_label: "Open".into(),
            source: samples::GITLAB,
            words: None,
            detail: None,
            progress: None,
        });
        cx.set_global(Directory(Rc::new(OneItem(item.clone(), Rc::default()))));
        cx.set_global(References(Rc::new(FindsBang88(key.clone()))));
        item
    });
    let unrelated = cx.update(|cx| cx.new(|_| 0_u32));
    let window = cx.add_window(|_, _| Description::default());
    cx.run_until_parked();
    let renders = window
        .update(cx, |view, window, _| {
            assert_eq!(chip_labels(window), ["acme/infra!88, Open, Add the 1.3 release files"]);
            view.renders
        })
        .unwrap();

    // Nothing shown changes: no render.
    unrelated.update(cx, |count, cx| {
        *count += 1;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(window.update(cx, |view, _, _| view.renders).unwrap(), renders);

    // The item is merged: the view renders again, by itself, and shows it.
    item.update(cx, |item, cx| {
        item.state = ItemState::Merged;
        item.state_label = "Merged".into();
        cx.notify();
    });
    cx.run_until_parked();
    window
        .update(cx, |view, window, _| {
            assert!(view.renders > renders, "the view was not redrawn");
            assert_eq!(
                chip_labels(window),
                ["acme/infra!88, Merged, Add the 1.3 release files"]
            );
        })
        .unwrap();
}

#[gpui_kit::test]
fn the_keyboard_reaches_an_item_in_a_text_and_opens_it(cx: &mut TestAppContext) {
    let key = ItemKey::change("gitlab", "gitlab.com", "acme/infra", 88);
    let opened: Rc<RefCell<Vec<ItemKey>>> = Rc::default();
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
        let item = cx.new(|_| ItemSnapshot {
            key: key.clone(),
            item_type: ItemType::MergeRequest,
            state: ItemState::Open,
            title: "Add the 1.3 release files".into(),
            reference: "acme/infra!88".into(),
            state_label: "Open".into(),
            source: samples::GITLAB,
            words: None,
            detail: None,
            progress: None,
        });
        cx.set_global(Directory(Rc::new(OneItem(item, opened.clone()))));
        cx.set_global(References(Rc::new(FindsBang88(key.clone()))));
    });
    let (_, cx) = cx.add_window_view(|_, _| Description::default());
    cx.run_until_parked();
    // Tab until the chip, a link in the text, has the focus; Space does not follow a link,
    // Enter opens its item.
    for _ in 0..4 {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.focus_next(cx);
        });
        gargouille_ui::test_support::press(cx, "space");
        assert!(opened.borrow().is_empty(), "Space does not follow a link");
        gargouille_ui::test_support::press(cx, "enter");
        if !opened.borrow().is_empty() {
            break;
        }
    }
    assert_eq!(*opened.borrow(), [key], "Enter on the chip opens its item");
}

/// Change 88 of acme/infra on the web.
const CHANGE: &str = "https://gitlab.com/acme/infra/-/merge_requests/88";

/// What was asked of an item: its key, and the link it was named by.
type Asked = Rc<RefCell<Vec<(ItemKey, Option<String>)>>>;

/// Knows change 88 of acme/infra when `known`; what was opened, and whose menu was.
struct Follows {
    known: Option<Entity<ItemSnapshot>>,
    opened: Asked,
    menus: Asked,
}

impl ItemDirectory for Follows {
    fn item(&self, _: &ItemKey, _: &mut App) -> Option<Entity<ItemSnapshot>> {
        self.known.clone()
    }

    fn open(&self, key: &ItemKey, link: Option<&ItemLink>, _: &mut Window, _: &mut App) {
        let url = link.map(|link| link.url.clone());
        self.opened.borrow_mut().push((key.clone(), url));
    }

    fn menu(&self, key: &ItemKey, link: Option<&ItemLink>, _: &mut Window, _: &mut App) -> Menu {
        let url = link.map(|link| link.url.clone());
        self.menus.borrow_mut().push((key.clone(), url));
        Menu::new().item(MenuItem::new("Copy link"))
    }
}

fn change() -> ItemKey {
    ItemKey::change("gitlab", "gitlab.com", "acme/infra", 88)
}

/// Change 88, open.
fn snapshot() -> ItemSnapshot {
    ItemSnapshot {
        key: change(),
        item_type: ItemType::MergeRequest,
        state: ItemState::Open,
        title: "Add the release files".into(),
        reference: "acme/infra!88".into(),
        state_label: "Open".into(),
        source: samples::GITLAB,
        words: None,
        detail: None,
        progress: None,
    }
}

/// Finds `!88` and the links to it, and reads the comment they point at.
struct ReadsLinks;

impl ReferenceResolver for ReadsLinks {
    fn find(&self, text: &str, _: Option<&gargouille_model::Container>) -> Vec<(Range<usize>, ItemKey)> {
        let mut found: Vec<_> = text
            .match_indices("!88")
            .map(|(start, found)| (start..start + found.len(), change()))
            .chain(text.match_indices(CHANGE).map(|(start, _)| {
                let rest = &text[start..];
                let end = rest.find([' ', '<', '>', '\n']).unwrap_or(rest.len());
                let link = rest[..end].trim_end_matches(['.', ',']);
                (start..start + link.len(), change())
            }))
            .collect();
        found.sort_by_key(|(range, _)| range.start);
        found
    }

    fn link(&self, url: &str) -> Option<ShownLink> {
        let tail = url.strip_prefix(CHANGE)?;
        let target = tail.strip_prefix("#note_").map(|id| LinkTarget::Comment(id.to_owned()));
        Some(ShownLink {
            words: target.is_some().then(|| "(comment)".into()),
            link: ItemLink {
                // A link to a wiki's page named as the change is not the change's.
                key: if tail.starts_with("/wiki") {
                    ItemKey::issue("gitlab", "gitlab.com", "acme/infra", 1)
                } else {
                    change()
                },
                target,
                url: url.to_owned(),
            },
        })
    }
}

/// A view of whatever `T` draws.
struct Draws<T>(T);

impl<T: Fn() -> gpui_kit::AnyElement + 'static> Render for Draws<T> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(TextSelectionLayer).child((self.0)())
    }
}

/// `draws` in a window, in an app that knows change 88 when `known`: what was opened, and the
/// menus asked for.
fn follows(
    known: bool,
    draws: impl Fn() -> gpui_kit::AnyElement + 'static,
    cx: &mut TestAppContext,
) -> (Asked, Asked, &mut VisualTestContext) {
    let (opened, menus) = (Asked::default(), Asked::default());
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
        let known = known.then(|| cx.new(|_| snapshot()));
        let (opened, menus) = (opened.clone(), menus.clone());
        cx.set_global(Directory(Rc::new(Follows { known, opened, menus })));
        cx.set_global(References(Rc::new(ReadsLinks)));
    });
    let (_, cx) = cx.add_window_view(|_, _| Draws(draws));
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    (opened, menus, cx)
}

/// The ids of the links drawn, in order.
fn chips(cx: &mut VisualTestContext) -> Vec<gpui_kit::ElementId> {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .filter_map(|node| node.path().last().cloned())
            .collect()
    })
}

/// Two comments of one item in a paragraph, then the item by a bare link and by its reference.
fn two_comments() -> gpui_kit::AnyElement {
    Markdown::new(
        "said",
        format!("See {CHANGE}#note_1 and <{CHANGE}#note_2>, of {CHANGE}, that is !88."),
    )
    .into_any_element()
}

/// The links [`two_comments`] names the change by, in order.
fn links_of_two_comments() -> Vec<(ItemKey, Option<String>)> {
    [Some("#note_1"), Some("#note_2"), Some(""), None]
        .map(|tail| (change(), tail.map(|tail| format!("{CHANGE}{tail}"))))
        .to_vec()
}

#[gpui_kit::test]
fn a_chip_says_what_its_link_points_at_in_its_text_its_name_and_its_menus(cx: &mut TestAppContext) {
    let (_, _, cx) = follows(true, two_comments, cx);
    cx.update(|window, _| {
        assert_eq!(
            chip_labels(window),
            [
                "acme/infra!88 (comment), Open, Add the release files",
                "acme/infra!88 (comment), Open, Add the release files",
                "acme/infra!88, Open, Add the release files",
                "acme/infra!88, Open, Add the release files",
            ]
        );
        for (name, count) in [("acme/infra!88 (comment)", 2), ("acme/infra!88", 2)] {
            let named = window
                .find_all_by_role(Role::Group)
                .into_iter()
                .filter(|group| group.label() == Some(name))
                .count();
            assert_eq!(named, count, "{name}, what a menu is about");
        }
    });
    let widths: Vec<_> = chips(cx)
        .into_iter()
        .map(|id| cx.update(|window, _| window.find(id).bounds().size.width))
        .collect();
    assert_eq!((widths[0], widths[2]), (widths[1], widths[3]));
    assert!(widths[0] > widths[2] * 1.2, "the words are drawn too: {widths:?}");
}

#[gpui_kit::test]
fn a_click_and_a_right_click_give_the_link_the_chip_was_made_from(cx: &mut TestAppContext) {
    let (opened, menus, cx) = follows(true, two_comments, cx);
    let ids = chips(cx);
    let distinct: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!((ids.len(), distinct.len()), (4, 4), "each chip its own: {ids:?}");
    for id in ids {
        cx.update(|window, cx| window.click(id.clone(), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.right_click(id, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
    assert_eq!(*opened.borrow(), links_of_two_comments(), "clicked");
    assert_eq!(*menus.borrow(), links_of_two_comments(), "right clicked");
}

#[gpui_kit::test]
fn enter_and_the_menu_key_give_the_link_as_the_mouse_does(cx: &mut TestAppContext) {
    let (opened, menus, cx) = follows(true, two_comments, cx);
    for id in chips(cx) {
        // Tab until this chip has the focus.
        for _ in 0..8 {
            let there = cx.update(|window, cx| {
                window.render_frame(cx);
                window.find(id.clone()).focused() == Some(true)
            });
            if there {
                break;
            }
            cx.update(|window, cx| window.focus_next(cx));
        }
        gargouille_ui::test_support::press(cx, "enter");
        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
    assert_eq!(*opened.borrow(), links_of_two_comments(), "Enter");
    assert_eq!(*menus.borrow(), links_of_two_comments(), "Shift+F10");
}

#[gpui_kit::test]
fn the_hover_card_is_the_items_whatever_its_link_points_at(cx: &mut TestAppContext) {
    let draws = || Markdown::new("said", format!("See {CHANGE}#note_1.")).into_any_element();
    let (_, _, cx) = follows(true, draws, cx);
    let id = chips(cx).remove(0);
    let chip = cx.update(|window, _| window.find(id).bounds());
    cx.simulate_mouse_move(chip.center(), None, Modifiers::none());
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find_all_by_role(Role::Group)
                .into_iter()
                .any(|group| group.label() == Some("acme/infra!88, Open, Add the release files")),
            "the item's card"
        );
    });
}

#[gpui_kit::test]
#[expect(clippy::disallowed_methods, reason = "where a test clicks, not a size drawn")]
fn an_item_nobody_knows_stays_the_text_it_was_until_it_is_learned(cx: &mut TestAppContext) {
    let (opened, _, cx) = follows(false, two_comments, cx);
    let labels = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.render_frame(cx);
            chip_labels(window)
        })
    };
    assert_eq!(labels(cx), Vec::<String>::new(), "no chip");
    let texts = cx.update(|window, _| gpui_kit::base::test_support::texts(window));
    let said = format!("See {CHANGE}#note_1 and {CHANGE}#note_2, of {CHANGE}, that is !88.");
    assert_eq!(texts.last().map(|text| text.text().to_owned()), Some(said));
    // A link as any other: it opens its address.
    let start = cx.update(|window, _| window.find("said").bounds().origin);
    cx.simulate_click(point(start.x + px(60.), start.y + px(8.)), Modifiers::none());
    assert_eq!(cx.opened_url(), Some(format!("{CHANGE}#note_1")));
    assert!(opened.borrow().is_empty(), "nothing the app can open");

    let known = cx.update(|_, cx| cx.new(|_| snapshot()));
    cx.update(|_, cx| {
        cx.set_global(Directory(Rc::new(Follows {
            known: Some(known),
            opened: opened.clone(),
            menus: Asked::default(),
        })));
    });
    let names = labels(cx);
    assert_eq!(names.len(), 4, "learned, each is a chip: {names:?}");
    assert!(names.iter().all(|name| name.starts_with("acme/infra!88")), "{names:?}");
}

#[gpui_kit::test]
fn a_link_of_another_item_than_the_chips_is_none(cx: &mut TestAppContext) {
    let draws = || ItemChip::new("chip", change(), format!("{CHANGE}/wiki")).into_any_element();
    let (opened, _, cx) = follows(true, draws, cx);
    let id = chips(cx).remove(0);
    cx.update(|window, cx| window.click(id, cx));
    assert_eq!(*opened.borrow(), [(change(), None)]);
}

/// The whole text of the Markdown `said`, selected by a drag and read as it is copied.
fn copied(said: String, cx: &mut TestAppContext) -> String {
    let draws = move || Markdown::new("said", said.clone()).into_any_element();
    let (_, _, cx) = follows(true, draws, cx);
    let text = cx.update(|window, cx| {
        window.render_frame(cx);
        window.find("said").bounds()
    });
    cx.simulate_mouse_down(text.origin, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(text.right(), text.bottom()), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        TextSelection::selected_text(window, cx).trim().to_owned()
    })
}

#[gpui_kit::test]
fn copying_a_text_gives_the_links_and_references_written(cx: &mut TestAppContext) {
    let said = format!("See {CHANGE}#note_1 and !88 now");
    assert_eq!(copied(said.clone(), cx), said);
}

#[gpui_kit::test]
fn copying_an_autolink_gives_its_address(cx: &mut TestAppContext) {
    assert_eq!(
        copied(format!("See <{CHANGE}?a_b=1&c=*d*#note_1> now"), cx),
        format!("See {CHANGE}?a_b=1&c=*d*#note_1 now")
    );
}

#[gpui_kit::test]
fn a_chip_says_its_items_words_unless_its_link_has_its_own(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
        let known = Some(cx.new(|_| ItemSnapshot {
            words: Some("(stack of 11)".into()),
            ..snapshot()
        }));
        let (opened, menus) = (Asked::default(), Asked::default());
        cx.set_global(Directory(Rc::new(Follows { known, opened, menus })));
        cx.set_global(References(Rc::new(ReadsLinks)));
    });
    let (_, cx) = cx.add_window_view(|_, _| Draws(two_comments));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            chip_labels(window),
            [
                "acme/infra!88 (comment), Open, Add the release files",
                "acme/infra!88 (comment), Open, Add the release files",
                "acme/infra!88 (stack of 11), Open, Add the release files",
                "acme/infra!88 (stack of 11), Open, Add the release files",
            ]
        );
    });
}

#[gpui_kit::test]
fn a_card_says_where_a_stack_stands(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| {
        Draws(|| {
            let item = ItemSnapshot {
                detail: Some("into main · 1 merged".into()),
                progress: Some(StackedProgress {
                    label: "1 of 2 merged, 1 failing".into(),
                    changes: vec![StackedStatus::Merged, StackedStatus::Failed],
                }),
                ..snapshot()
            };
            ItemCard::new("card", item).into_any_element()
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        let texts = gpui_kit::base::test_support::texts(window);
        assert!(texts.iter().any(|text| text.text() == "into main · 1 merged"));
        let bar = &window.find_all_by_role(Role::ProgressIndicator)[0];
        assert_eq!(bar.label(), Some("1 of 2 merged, 1 failing"));
    });
}
