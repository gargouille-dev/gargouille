//! A stack of changes: its rows are one tab stop the arrows move in, the strip over one of its
//! changes goes to the others from the keyboard, its dropdown opens on the current one and gives
//! the focus back, and everything its colours say is said in words.

#![expect(clippy::disallowed_methods, reason = "a window's size, in pixels as a window has")]

use gargouille_model::{ItemKey, ItemState, ItemType};
use gargouille_ui::test_support::press;
use gargouille_ui::tokens::{ControlSize, ScrollbarWidth, Width};
use gargouille_ui::{
    Button, CheckState, ChecksStatus, ContextChip, IconName, ItemMark, LinkedItem, StackBody, StackEntry, StackStrip,
    StackStripLabels, StackTarget, StackedStatus, samples,
};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    Context, Entity, FocusHandle, Modifiers, Role, TestAppContext, VisualTestContext, Window, div, px, size,
};

const LIST: &str = "Pull requests of the stack";
const PREVIOUS: &str = "Previous";
const NEXT: &str = "Next";

fn key(place: usize) -> ItemKey {
    ItemKey::change("github", "github.com", "acme/widget", 1000 + place as u64)
}

/// A stack of `count`: the first merged, the second failing, the third running, the others passed.
fn entries(count: usize) -> Vec<StackEntry> {
    (1..=count)
        .map(|place| {
            let (state, status, label) = match place {
                1 => (ItemState::Merged, StackedStatus::Merged, "Merged"),
                2 => (ItemState::Open, StackedStatus::Failed, "Open, checks failing"),
                3 => (ItemState::Open, StackedStatus::Running, "Open, checks running"),
                _ => (ItemState::Open, StackedStatus::Passed, "Open, checks passed"),
            };
            StackEntry {
                key: key(place),
                mark: ItemMark::new(ItemType::PullRequest, state, samples::GITHUB),
                reference: format!("#{}", 1000 + place).into(),
                title: "A title far longer than the row it is on, so that it is cut at its end".into(),
                status,
                status_label: label.into(),
            }
        })
        .collect()
}

/// The name of the row at `place`.
fn row(place: usize) -> String {
    let entry = &entries(place)[place - 1];
    format!("{place}, {}, {}, {}", entry.reference, entry.status_label, entry.title)
}

/// A page showing a stack, or one of its changes under the strip.
struct Page {
    count: usize,
    known: bool,
    /// The change shown, from 1; the whole stack without one.
    shown: Option<usize>,
    went: Vec<StackTarget>,
    body: FocusHandle,
}

impl Page {
    fn go(&mut self, target: &StackTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.went.push(target.clone());
        self.shown = match target {
            StackTarget::Whole => None,
            StackTarget::Change(target) => (1..=self.count).find(|place| key(*place) == *target),
        };
        if self.shown.is_none() {
            window.focus(&self.body, cx);
        }
        cx.notify();
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.count;
        let entries = if self.known { entries(count) } else { Vec::new() };
        let page = cx.entity();
        let go = move |target: &StackTarget, window: &mut Window, cx: &mut gpui_kit::App| {
            page.update(cx, |page, cx| page.go(target, window, cx));
        };
        div().size_full().child(
            div().w(Width::Margin).child(match self.shown {
                None => StackBody::new("body", LIST, "1 merged, 1 failing, 1 running", entries)
                    .track_focus(&self.body)
                    .on_open(move |key, window, cx| go(&StackTarget::Change(key.clone()), window, cx))
                    .into_any_element(),
                Some(place) => StackStrip::new(
                    "strip",
                    place,
                    ItemState::Open,
                    entries,
                    StackStripLabels {
                        place: format!("{place} of {count}").into(),
                        list: LIST.into(),
                        whole: "Whole stack".into(),
                        whole_detail: format!("1 of {count} merged").into(),
                        previous: PREVIOUS.into(),
                        next: NEXT.into(),
                        loading: "Loading".into(),
                    },
                )
                .on_go(go)
                .into_any_element(),
            }),
        )
    }
}

fn page(cx: &mut TestAppContext, count: usize, shown: Option<usize>) -> (Entity<Page>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (page, cx) = cx.add_window_view(|_, cx| Page {
        count,
        known: true,
        shown,
        went: Vec::new(),
        // As an owner makes it: the list is what makes it a tab stop.
        body: cx.focus_handle(),
    });
    cx.simulate_resize(size(px(700.), px(600.)));
    draw(cx);
    (page, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
}

fn tab(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.focus_next(cx);
    });
    draw(cx);
}

fn keys(cx: &mut VisualTestContext, keys: &[&'static str]) {
    for key in keys {
        press(cx, key);
        draw(cx);
    }
}

fn went(page: &Entity<Page>, cx: &mut VisualTestContext) -> Vec<StackTarget> {
    page.read_with(cx, |page, _| page.went.clone())
}

/// The name of what has the focus.
fn focused(cx: &mut VisualTestContext) -> Option<String> {
    draw(cx);
    cx.update(|window, _| {
        [Role::Button, Role::ListBox]
            .into_iter()
            .flat_map(|role| window.find_all_by_role(role))
            .find(|element| element.focused() == Some(true))
            .and_then(|element| element.label().map(str::to_owned))
    })
}

fn place_button(place: usize, count: usize) -> String {
    format!("{LIST}: {place} of {count}")
}

fn is_open(cx: &mut VisualTestContext) -> bool {
    draw(cx);
    cx.update(|window, _| !window.find_all_by_role(Role::ListBox).is_empty())
}

#[gpui_kit::test]
fn the_rows_of_a_stack_are_one_tab_stop_and_enter_opens_the_one_the_keys_are_on(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 5, None);
    tab(cx);
    assert_eq!(focused(cx).as_deref(), Some(LIST));
    // At the ends, the arrows stay.
    keys(cx, &["up", "down", "down", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Change(key(3))]);
}

#[gpui_kit::test]
fn end_and_down_stay_on_the_last_change(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 40, None);
    tab(cx);
    keys(cx, &["end", "down", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Change(key(40))]);
}

#[gpui_kit::test]
fn the_body_says_in_words_what_its_colours_do(cx: &mut TestAppContext) {
    let (_, cx) = page(cx, 4, None);
    cx.update(|window, _| {
        for place in 1..=4 {
            assert_eq!(
                window.find_all_by_label(&row(place)).len(),
                1,
                "row {place} says its state"
            );
        }
        let bar = window.find_all_by_role(Role::ProgressIndicator);
        assert_eq!(bar[0].label(), Some("1 merged, 1 failing, 1 running"));
    });
}

#[gpui_kit::test]
fn the_checks_keep_their_place_when_a_title_is_cut(cx: &mut TestAppContext) {
    let (_, cx) = page(cx, 4, None);
    cx.update(|window, _| {
        let checks = window.find_by_label("Open, checks failing").bounds();
        let failing = window.find_by_label(&row(2)).bounds();
        assert!(checks.right() <= failing.right() && checks.left() > failing.center().x);
        assert_eq!(window.find_by_label(&row(1)).bounds().size.height, failing.size.height);
    });
}

#[gpui_kit::test]
fn a_click_on_a_row_or_on_its_checks_opens_the_change(cx: &mut TestAppContext) {
    for label in [row(2), "Open, checks failing".to_owned()] {
        let (page, cx) = page(cx, 4, None);
        let center = cx.update(|window, _| window.find_by_label(&label).bounds().center());
        cx.simulate_click(center, Modifiers::none());
        assert_eq!(went(&page, cx), [StackTarget::Change(key(2))], "{label}");
    }
}

#[gpui_kit::test]
fn previous_and_next_go_along_the_stack_and_stop_at_its_ends(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 3, Some(2));
    // The place, previous, next.
    tab(cx);
    assert_eq!(focused(cx), Some(place_button(2, 3)));
    tab(cx);
    tab(cx);
    assert_eq!(focused(cx).as_deref(), Some(NEXT));
    keys(cx, &["enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Change(key(3))]);
    // Next is disabled now: the focus is not lost with it.
    assert_eq!(focused(cx), Some(place_button(3, 3)));
    let next = cx.update(|window, _| window.find_by_label(NEXT).bounds().center());
    cx.simulate_click(next, Modifiers::none());
    assert_eq!(went(&page, cx).len(), 1, "nothing after the last");
    tab(cx);
    assert_eq!(focused(cx).as_deref(), Some(PREVIOUS));
    keys(cx, &["enter"]);
    assert_eq!(
        focused(cx).as_deref(),
        Some(PREVIOUS),
        "not at an end: it keeps the focus"
    );
    keys(cx, &["enter"]);
    assert_eq!(page.read_with(cx, |page, _| page.shown), Some(1));
    assert_eq!(focused(cx), Some(place_button(1, 3)));
}

#[gpui_kit::test]
fn the_only_change_of_a_stack_has_none_beside_it(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 1, Some(1));
    for label in [PREVIOUS, NEXT] {
        let center = cx.update(|window, _| window.find_by_label(label).bounds().center());
        cx.simulate_click(center, Modifiers::none());
    }
    assert_eq!(went(&page, cx), [] as [StackTarget; 0]);
    tab(cx);
    keys(cx, &["enter", "up", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Whole]);
}

#[gpui_kit::test]
fn the_dropdown_opens_on_the_current_change_and_gives_the_focus_back(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 5, Some(3));
    tab(cx);
    keys(cx, &["enter"]);
    assert!(is_open(cx));
    assert_eq!(focused(cx).as_deref(), Some(LIST));
    cx.update(|window, _| {
        let selected = |place| window.find_by_label(&row(place)).selected();
        assert_eq!(selected(3), Some(true));
        assert_eq!(selected(2), Some(false));
        assert_eq!(window.find_all_by_label("Whole stack, 1 of 5 merged").len(), 1);
    });
    keys(cx, &["escape"]);
    assert!(!is_open(cx));
    assert_eq!(focused(cx), Some(place_button(3, 5)), "Escape gives the focus back");
    keys(cx, &["enter", "down", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Change(key(4))], "from the current one");
    assert!(!is_open(cx), "a choice closes it");
    assert_eq!(focused(cx), Some(place_button(4, 5)));
    // Opened again, the keys start from the change shown now.
    keys(cx, &["enter", "down", "enter"]);
    assert_eq!(went(&page, cx).last(), Some(&StackTarget::Change(key(5))));
}

#[gpui_kit::test]
fn opened_with_the_mouse_it_leaves_the_focus_on_its_button(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 5, Some(3));
    for label in [place_button(3, 5), row(1)] {
        let center = cx.update(|window, _| window.find_by_label(&label).bounds().center());
        cx.simulate_click(center, Modifiers::none());
        draw(cx);
    }
    assert_eq!(went(&page, cx), [StackTarget::Change(key(1))]);
    assert_eq!(focused(cx), Some(place_button(1, 5)));
}

#[gpui_kit::test]
fn the_whole_stack_is_first_and_its_owner_moves_the_focus(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 5, Some(3));
    tab(cx);
    keys(cx, &["enter", "home", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Whole]);
    assert_eq!(focused(cx).as_deref(), Some(LIST), "on the body's rows");
}

#[gpui_kit::test]
fn a_long_stack_scrolls_the_current_change_in_view(cx: &mut TestAppContext) {
    let (_, cx) = page(cx, 40, Some(31));
    tab(cx);
    keys(cx, &["enter"]);
    draw(cx);
    let in_view = |cx: &mut VisualTestContext, place: usize| {
        cx.update(|window, _| {
            let list = window.find_all_by_role(Role::ListBox)[0].bounds();
            let row = window.find_by_label(&row(place)).bounds();
            assert!(list.bottom() <= window.viewport_size().height, "in the window");
            row.top() >= list.top() && row.bottom() <= list.bottom()
        })
    };
    assert!(in_view(cx, 31));
    cx.update(|window, _| {
        // Where the scrollbar is caught is clear of the rows' checks.
        let list = window.find_all_by_role(Role::ListBox)[0].bounds();
        let reach = ScrollbarWidth::Reach.rems().to_pixels(window.rem_size());
        let checks = window.find_all_by_label("Open, checks passed");
        assert!(
            !checks.is_empty()
                && checks
                    .iter()
                    .all(|check| check.bounds().right() <= list.right() - reach)
        );
    });
    assert!(!in_view(cx, 1));
    keys(cx, &["end"]);
    assert!(in_view(cx, 40), "the keys bring their row into view");
}

#[gpui_kit::test]
fn until_the_changes_are_known_the_strip_says_its_place_alone(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 5, Some(3));
    page.update(cx, |page, cx| {
        page.known = false;
        cx.notify();
    });
    draw(cx);
    tab(cx);
    tab(cx);
    assert_eq!(focused(cx), Some(place_button(3, 5)), "the arrows wait: no tab stop");
    keys(cx, &["enter"]);
    assert!(cx.update(|window, _| !window.find_all_by_label("Loading").is_empty()));
    keys(cx, &["down", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Whole], "the one row to choose");
}

struct Attached;

impl Render for Attached {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(ContextChip::new("stack", "widget#1065").words("(stack of 11)"))
    }
}

#[gpui_kit::test]
fn an_attached_stack_says_its_words_in_its_name(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|_, _| Attached);
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("stack").label(), Some("widget#1065 (stack of 11)"));
    });
}

/// A linked stack's row, with as many buttons on hover as the app's.
struct LinkedRow;

impl Render for LinkedRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str| Button::icon(id, IconName::Ellipsis, id).size(ControlSize::Sm);
        div().w(Width::Margin.rems()).child(
            LinkedItem::new(
                "row",
                ItemMark::new(ItemType::Stack, ItemState::Open, samples::GITHUB),
                "acme/widget#56",
                "Stack · 1 of 3 merged",
            )
            .on_click(|_, _, _| {})
            .at_rest(ChecksStatus::new("checks", CheckState::Failure, "1 failing"))
            .hover_action(button("tab"))
            .hover_action(button("browse"))
            .hover_action(button("more")),
        )
    }
}

#[gpui_kit::test]
fn a_linked_rows_checks_are_at_its_end_and_its_buttons_take_their_place(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| LinkedRow);
    draw(cx);
    cx.update(|window, _| {
        let checks = window.find_by_label("1 failing").bounds();
        let (first, last) = (
            window.find_by_label("tab").bounds(),
            window.find_by_label("more").bounds(),
        );
        assert!(
            (checks.right() - last.right()).abs() < px(1.),
            "both end where the row does"
        );
        assert!(first.left() <= checks.left() && first.right() < last.left());
        let title = window
            .find(gpui_kit::ElementId::from((gpui_kit::ElementId::from("row"), "title")))
            .bounds();
        assert!(title.right() <= first.left(), "no button is over the title");
    });
}

/// Opened before the changes are known: once they are, it is as if they had been.
#[gpui_kit::test]
fn the_dropdown_opened_while_loading_goes_to_the_current_change_once_loaded(cx: &mut TestAppContext) {
    let (page, cx) = page(cx, 40, Some(31));
    page.update(cx, |page, cx| {
        page.known = false;
        cx.notify();
    });
    tab(cx);
    keys(cx, &["enter"]);
    assert!(is_open(cx));

    page.update(cx, |page, cx| {
        page.known = true;
        cx.notify();
    });
    draw(cx);
    draw(cx);

    assert_eq!(focused(cx).as_deref(), Some(LIST), "the keys are still in it");
    cx.update(|window, _| {
        let list = window.find(gpui_kit::ElementId::from((
            gpui_kit::ElementId::from("strip"),
            "changes",
        )));
        let list = list.bounds();
        let current = window.find_by_label(&row(31)).bounds();
        assert!(
            list.top() <= current.top() && current.bottom() <= list.bottom(),
            "in view"
        );
    });
    keys(cx, &["down", "enter"]);
    assert_eq!(went(&page, cx), [StackTarget::Change(key(32))], "from the current one");
}
