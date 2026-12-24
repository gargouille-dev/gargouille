//! A page's margin brings an element in it to its top (`RegionScroll`): the element's first line,
//! whatever its height, asked for before or after it is laid out, in the frame that draws it; it
//! stays there while what is around it comes in, and never against the user.

#![expect(clippy::disallowed_methods, reason = "a test's geometry, in pixels")]

use gargouille_ui::tokens::Space;
use gargouille_ui::{Comment, Document, Label, RegionScroll};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Context, ElementId, Entity, FocusHandle, Pixels, ScrollDelta, TestAppContext, TestSupportExt as _,
    VisualTestContext, Window, div, point, px,
};

/// The height of the page, its margin's too: nothing is on top of the margin.
const HEIGHT: f32 = 400.;

/// A page whose margin holds a block (an image, a description), then comments of these heights.
struct Page {
    scroll: Option<RegionScroll>,
    above: f32,
    comments: Vec<f32>,
    focus: FocusHandle,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let comments = self.comments.iter().enumerate().map(|(index, height)| {
            let comment = Comment::new(name(index), "Ada Lovelace").body(div().h(px(*height)));
            match &self.scroll {
                Some(scroll) => scroll.target(name(index), comment),
                None => comment.into_any_element(),
            }
        });
        let item = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("above")
                    .test_support()
                    .track_focus(&self.focus)
                    .h(px(self.above))
                    .flex_shrink_0(),
            )
            .children(comments);
        let document = Document::new("doc", "acme/widget#42")
            .child(Label::new("The conversation"))
            .margin_item("acme/widget#42", item);
        div().h(px(HEIGHT)).w_full().child(match &self.scroll {
            Some(scroll) => document.margin_scroll(scroll),
            None => document,
        })
    }
}

fn name(index: usize) -> ElementId {
    ElementId::Name(format!("comment-{index}").into())
}

type Shown<'a> = (Entity<Page>, RegionScroll, &'a mut VisualTestContext);

/// The page, `before` told its scroll before the first frame.
fn page_asked<'a>(cx: &'a mut TestAppContext, comments: &[f32], before: impl FnOnce(&RegionScroll)) -> Shown<'a> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
    let scroll = RegionScroll::new();
    before(&scroll);
    let (held, comments) = (scroll.clone(), comments.to_vec());
    let (page, cx) = cx.add_window_view(|_, cx| Page {
        scroll: Some(held),
        above: 100.,
        comments,
        focus: cx.focus_handle(),
    });
    cx.update(|window, cx| window.render_frame(cx));
    (page, scroll, cx)
}

fn page<'a>(cx: &'a mut TestAppContext, comments: &[f32]) -> Shown<'a> {
    page_asked(cx, comments, |_| {})
}

/// Changes the page, then draws it once.
fn change(page: &Entity<Page>, cx: &mut VisualTestContext, change: impl FnOnce(&mut Page)) {
    cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            change(page);
            cx.notify();
        });
        window.render_frame(cx);
    });
}

/// How far under the margin's top the comment `index` starts.
fn top(cx: &mut VisualTestContext, index: usize) -> Pixels {
    cx.update(|window, _| {
        let margin = window.find((ElementId::from("doc"), "margin")).bounds();
        window.find(name(index)).bounds().top() - margin.top()
    })
}

/// Where the margin's first line is when it isn't scrolled: where what is brought into view goes.
fn first_line(cx: &mut VisualTestContext) -> Pixels {
    cx.update(|window, _| window.pixel_snap(Space::Md.rems().to_pixels(window.rem_size())))
}

/// Turns the wheel over the margin, `by` pixels down.
fn wheel(cx: &mut VisualTestContext, by: f32) {
    cx.update(|window, cx| {
        window.scroll(
            (ElementId::from("doc"), "margin"),
            ScrollDelta::Pixels(point(px(0.), px(-by))),
            cx,
        );
        window.render_frame(cx);
    });
}

const SHORT: &[f32] = &[60., 60., 60., 60., 60., 60., 60., 60., 60., 60., 60., 60.];

#[gpui_kit::test]
fn a_short_comment_comes_to_the_top(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    // In sight already, and still brought to the top.
    scroll.reveal(name(2));
    change(&page, cx, |_| {});
    assert_eq!(top(cx, 2), first_line(cx));
    cx.update(|window, cx| {
        assert_eq!(window.simulate_next_frame(cx), 0, "in one frame: it asks for no other");
    });
}

#[gpui_kit::test]
fn a_comment_taller_than_the_margin_shows_its_first_line(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, &[60., 60., 2000., 60.]);
    scroll.reveal(name(2));
    change(&page, cx, |_| {});
    assert_eq!(top(cx, 2), first_line(cx));
}

#[gpui_kit::test]
fn a_comment_near_the_end_comes_as_near_the_top_as_it_can(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    let last = SHORT.len() - 1;
    scroll.reveal(name(last));
    change(&page, cx, |_| {});
    let (bottom, end) = cx.update(|window, _| {
        let margin = window.find((ElementId::from("doc"), "margin")).bounds();
        let padding = window.pixel_snap(Space::Xl.rems().to_pixels(window.rem_size()));
        (window.find(name(last)).bounds().bottom(), margin.bottom() - padding)
    });
    assert_eq!(bottom, end, "scrolled to the end, not past it");
    // What comes after it makes the room it lacked.
    change(&page, cx, |page| page.comments.extend([400.]));
    assert_eq!(top(cx, last), first_line(cx));
}

#[gpui_kit::test]
fn a_comment_asked_for_before_the_first_layout_is_at_the_top_in_the_first_frame(cx: &mut TestAppContext) {
    let (_, _, cx) = page_asked(cx, SHORT, |scroll| scroll.reveal(name(4)));
    assert_eq!(top(cx, 4), first_line(cx));
}

#[gpui_kit::test]
fn a_comment_asked_for_before_it_came_is_brought_as_it_comes(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, &[60., 60.]);
    scroll.reveal(name(4));
    change(&page, cx, |_| {});
    assert!(top(cx, 0) > first_line(cx), "nothing moves for what isn't there");
    change(&page, cx, |page| page.comments = SHORT.to_vec());
    assert_eq!(top(cx, 4), first_line(cx));
}

#[gpui_kit::test]
fn what_loads_above_doesnt_push_it_away(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    scroll.reveal(name(3));
    change(&page, cx, |_| {});
    // An image over it loads.
    change(&page, cx, |page| page.above = 700.);
    assert_eq!(top(cx, 3), first_line(cx));
}

#[gpui_kit::test]
fn asked_for_again_it_comes_back(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    scroll.reveal(name(3));
    change(&page, cx, |_| {});
    wheel(cx, 90.);
    assert_eq!(top(cx, 3), first_line(cx) - px(90.), "the user scrolled on");
    scroll.reveal(name(3));
    change(&page, cx, |_| {});
    assert_eq!(top(cx, 3), first_line(cx));
    // Another one, right after.
    scroll.reveal(name(1));
    change(&page, cx, |_| {});
    assert_eq!(top(cx, 1), first_line(cx));
}

#[gpui_kit::test]
fn a_scroll_by_the_user_is_never_fought(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    scroll.reveal(name(3));
    change(&page, cx, |_| {});
    wheel(cx, -40.);
    assert_eq!(top(cx, 3), first_line(cx) + px(40.));
    change(&page, cx, |_| {});
    assert_eq!(
        top(cx, 3),
        first_line(cx) + px(40.),
        "redrawn, it stays where the user left it"
    );
    change(&page, cx, |page| page.above += 50.);
    assert_eq!(
        top(cx, 3),
        first_line(cx) + px(90.),
        "what loads no longer moves the region"
    );
}

#[gpui_kit::test]
fn a_scroll_before_the_comment_came_gives_up_on_it(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, &[300., 300.]);
    scroll.reveal(name(4));
    change(&page, cx, |_| {});
    wheel(cx, 50.);
    let read = top(cx, 0);
    change(&page, cx, |page| page.comments.extend([300., 300., 300.]));
    assert_eq!(top(cx, 0), read, "the user reads something else now");
}

#[gpui_kit::test]
fn a_press_in_the_margin_ends_it(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    // Near the end, what is above it is in sight: unfolded by a click, it must not leave.
    scroll.reveal(name(11));
    change(&page, cx, |_| {});
    let read = top(cx, 9);
    cx.update(|window, cx| window.click(name(9), cx));
    change(&page, cx, |page| page.comments[9] = 500.);
    assert_eq!(top(cx, 9), read, "what the user unfolds stays under the pointer");
}

#[gpui_kit::test]
fn a_key_in_the_margin_ends_it(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    scroll.reveal(name(11));
    change(&page, cx, |_| {});
    let read = top(cx, 9);
    cx.update(|window, cx| {
        let focus = page.read(cx).focus.clone();
        window.focus(&focus, cx);
        window.render_frame(cx);
    });
    gargouille_ui::test_support::press(cx, "enter");
    change(&page, cx, |page| page.comments[9] = 500.);
    assert_eq!(top(cx, 9), read, "what the user unfolds stays in place");
}

#[gpui_kit::test]
fn the_first_element_is_at_the_top_already_at_every_text_size(cx: &mut TestAppContext) {
    let (page, scroll, cx) = page(cx, SHORT);
    for size in [12., 13., 14., 15., 17., 18.] {
        cx.update(|_, cx| gargouille_ui::theme::set_text_size(px(size), cx));
        change(&page, cx, |page| {
            page.above = 0.;
            page.scroll = Some(RegionScroll::new());
        });
        let rest = top(cx, 0);
        change(&page, cx, |page| page.scroll = Some(scroll.clone()));
        scroll.reveal(name(0));
        change(&page, cx, |_| {});
        assert_eq!(top(cx, 0), rest, "nothing moves at {size}");
    }
}

#[gpui_kit::test]
fn a_margin_without_a_scroll_of_its_owners_is_as_it_was(cx: &mut TestAppContext) {
    let (page, _, cx) = page(cx, SHORT);
    let places = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            (0..SHORT.len())
                .map(|index| window.find(name(index)).bounds())
                .collect::<Vec<_>>()
        })
    };
    let with = places(cx);
    change(&page, cx, |page| page.scroll = None);
    assert_eq!(places(cx), with, "a scroll lays nothing out otherwise");
    wheel(cx, 70.);
    assert_eq!(places(cx)[0].top(), with[0].top() - px(70.), "the user scrolls it");
}
