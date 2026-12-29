//! What is open, as a page: the reading column, and the margin beside it, its linked items on
//! top, in place whatever the chosen item's length; a conversation's start, its composer in the
//! middle, what the agent reads removable. A text selection stays in the column it started in.

use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    AgentState, AgentStatus, Button, ButtonVariant, Composer, ComposerState, ContextChip, ConversationStart, Document,
    DocumentHead, IconName, ItemMark, Label, LinkedItem, LinkedItems, Markdown, SessionSetting, Tab, TabBar,
};
use gpui_kit::base::{TextSelection, TextSelectionLayer};
use gpui_kit::component::Icon;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    Bounds, Context, Entity, Modifiers, MouseButton, Pixels, Point, Role, TestAppContext, TestSupportExt as _,
    VisualTestContext, Window, div, point, px,
};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gargouille_ui::theme::set_mode(ThemeMode::Light, cx);
    });
}

/// A document with a margin: the chosen item short or long.
struct Page {
    long: bool,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let paragraphs = if self.long { 30 } else { 1 };
        div().size_full().child(
            Document::new("doc", "acme/infra!88")
                .child(Button::new("in-reading", "Reply").variant(ButtonVariant::Outline))
                .margin(
                    "Linked to acme/infra!88",
                    div().child(Button::new("linked-first", "acme/widget#42")),
                    div()
                        .flex()
                        .flex_col()
                        .children((0..paragraphs).map(|n| Label::new(format!("Paragraph {n}"))))
                        .child(Button::new("in-item", "Review code")),
                ),
        )
    }
}

fn page(cx: &mut TestAppContext) -> (Entity<Page>, &mut VisualTestContext) {
    init(cx);
    let (page, cx) = cx.add_window_view(|_, _| Page { long: false });
    cx.update(|window, cx| window.render_frame(cx));
    (page, cx)
}

#[gpui_kit::test]
fn the_margin_is_a_complementary_landmark_named_by_its_label(cx: &mut TestAppContext) {
    let (_, cx) = page(cx);
    cx.update(|window, _| {
        let margin = window
            .find_all_by_label("Linked to acme/infra!88")
            .into_iter()
            .find(|element| element.role() == Some(Role::Complementary));
        assert!(margin.is_some(), "the margin is named, as a complementary landmark");
    });
}

#[gpui_kit::test]
fn the_linked_items_stay_in_place_whatever_the_chosen_items_length(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    let short = cx.update(|window, _| window.find("linked-first").bounds());
    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.long = true;
            cx.notify();
        });
    });
    cx.update(|window, cx| window.render_frame(cx));
    let long = cx.update(|window, _| window.find("linked-first").bounds());
    assert_eq!(short, long, "choosing a longer item moves nothing above it");
}

#[gpui_kit::test]
fn tab_goes_through_the_reading_column_then_the_margin(cx: &mut TestAppContext) {
    let (_, cx) = page(cx);
    let order: Vec<_> = cx.update(|window, cx| {
        (0..3)
            .filter_map(|_| {
                window.focus_next(cx);
                window.render_frame(cx);
                ["in-reading", "linked-first", "in-item"]
                    .into_iter()
                    .find(|id| window.find(*id).focused() == Some(true))
            })
            .collect()
    });
    assert_eq!(order, ["in-reading", "linked-first", "in-item"]);
}

/// A conversation's start, its chips removed by their buttons.
struct Start {
    composer: Entity<ComposerState>,
    chips: Vec<&'static str>,
    min_lines: bool,
}

impl Render for Start {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composer = Composer::new("box", &self.composer, "Message to Claude", "Send", "Stop");
        let start = self.chips.iter().fold(
            ConversationStart::new("start", "Start a conversation about acme/infra#57", composer)
                .context_label("Claude reads")
                .suggestion(Button::new("suggestion", "Sum up the discussion").variant(ButtonVariant::Ghost)),
            |start, reference| {
                let reference = *reference;
                start.context(ContextChip::new(reference, reference).on_remove(
                    format!("Leave out {reference}"),
                    cx.listener(move |start, _, _, cx| {
                        start.chips.retain(|chip| *chip != reference);
                        cx.notify();
                    }),
                ))
            },
        );
        let plain = Composer::new("plain", &self.composer, "Plain composer", "Send", "Stop");
        div()
            .size_full()
            .flex()
            .child(div().flex_1().child(start))
            .when(self.min_lines, |row| row.child(div().w_64().child(plain)))
    }
}

fn start(cx: &mut TestAppContext, min_lines: bool) -> (Entity<Start>, &mut VisualTestContext) {
    init(cx);
    let (start, cx) = cx.add_window_view(move |window, cx| Start {
        composer: cx.new(|cx| ComposerState::new("Ask Claude", window, cx)),
        chips: vec!["acme/infra#57", "KEY-1288"],
        min_lines,
    });
    cx.update(|window, cx| window.render_frame(cx));
    (start, cx)
}

#[gpui_kit::test]
fn the_start_is_a_named_group_its_composer_taller_than_a_plain_one(cx: &mut TestAppContext) {
    let (_, cx) = start(cx, true);
    cx.update(|window, _| {
        let group = window.find("start");
        assert_eq!(group.role(), Some(Role::Group));
        assert_eq!(group.label(), Some("Start a conversation about acme/infra#57"));
        let started = window.find("box").bounds().size.height;
        let plain = window.find("plain").bounds().size.height;
        assert!(started > plain, "three lines at least: {started:?} over {plain:?}");
    });
}

#[gpui_kit::test]
fn a_chip_s_button_leaves_it_out_from_the_keyboard_too(cx: &mut TestAppContext) {
    let (start, cx) = start(cx, false);
    let reached = cx.update(|window, cx| {
        (0..8).any(|_| {
            window.focus_next(cx);
            window.render_frame(cx);
            window
                .find_all_by_label("Leave out KEY-1288")
                .into_iter()
                .any(|button| button.role() == Some(Role::Button) && button.focused() == Some(true))
        })
    });
    assert!(reached, "Tab reaches the chip's remove button");
    let enter = gpui_kit::Keystroke::parse("enter").expect("a keystroke");
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke: enter });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&start, |start, _| start.chips.clone()),
        ["acme/infra#57"]
    );
}

/// A start with its settings under the composer: the agent, where it runs, how; in a column as
/// narrow as a dialog when `narrow`, a long repository picked.
struct Settled {
    composer: Entity<ComposerState>,
    narrow: bool,
}

impl Render for Settled {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let composer = Composer::new("settled-box", &self.composer, "Message to Claude", "Send", "Stop");
        let place = if self.narrow {
            "kubernetes-sigs/cluster-api-provider-azure"
        } else {
            "podman-desktop/podman-desktop"
        };
        let start = ConversationStart::new("settled", "Start a new session", composer)
            .settings_label("Session settings")
            .setting(SessionSetting::new("agent", "Agent", IconName::Bot, "Claude · Opus"))
            .setting(SessionSetting::new(
                "place",
                "Where it runs",
                IconName::FolderGit2,
                place,
            ))
            .setting(SessionSetting::new(
                "worktree",
                "Worktree",
                IconName::GitBranch,
                "New worktree",
            ))
            .suggestion(Button::new("ask", "Sum up the discussion").variant(ButtonVariant::Ghost));
        div().size_full().child(
            div()
                .when(self.narrow, |column| column.w(gargouille_ui::tokens::Width::Dialog))
                .child(start),
        )
    }
}

fn settled(cx: &mut TestAppContext, narrow: bool) -> (Entity<Settled>, &mut VisualTestContext) {
    init(cx);
    let (view, cx) = cx.add_window_view(move |window, cx| Settled {
        composer: cx.new(|cx| ComposerState::new("Ask Claude", window, cx)),
        narrow,
    });
    cx.update(|window, cx| window.render_frame(cx));
    (view, cx)
}

#[gpui_kit::test]
fn the_settings_sit_under_the_composer_before_the_suggestions(cx: &mut TestAppContext) {
    let (_, cx) = settled(cx, false);
    cx.update(|window, _| {
        let composer = window.find("settled-box").bounds();
        let (agent, place, worktree) = (
            window.find("agent").bounds(),
            window.find("place").bounds(),
            window.find("worktree").bounds(),
        );
        let ask = window.find("ask").bounds();
        assert!(agent.top() >= composer.bottom(), "under the composer");
        assert_eq!(agent.left(), composer.left(), "from its start edge");
        assert!(
            agent.right() <= place.left() && place.right() <= worktree.left(),
            "in a row, in order"
        );
        assert_eq!(agent.top(), worktree.top(), "on one line");
        assert!(ask.top() >= agent.bottom(), "the suggestions after them");
    });
}

#[gpui_kit::test]
fn a_setting_is_named_by_what_it_sets_and_its_value_in_a_named_group(cx: &mut TestAppContext) {
    let (_, cx) = settled(cx, false);
    cx.update(|window, _| {
        assert_eq!(window.find("worktree").label(), Some("Worktree: New worktree"));
        assert_eq!(window.find("agent").label(), Some("Agent: Claude · Opus"));
        let group = window.find((gpui_kit::ElementId::from("settled"), "settings"));
        assert_eq!(group.role(), Some(Role::Group));
        assert_eq!(group.label(), Some("Session settings"));
    });
}

#[gpui_kit::test]
fn narrow_the_settings_wrap_and_a_long_value_is_cut(cx: &mut TestAppContext) {
    let (_, cx) = settled(cx, true);
    cx.update(|window, _| {
        let composer = window.find("settled-box").bounds();
        for id in ["agent", "place", "worktree"] {
            let setting = window.find(id).bounds();
            assert!(
                setting.right() <= composer.right(),
                "{id} stays inside the column: {setting:?} in {composer:?}"
            );
        }
        let (agent, worktree) = (window.find("agent").bounds(), window.find("worktree").bounds());
        assert!(worktree.top() > agent.top(), "the row wraps");
        assert_eq!(
            window.find("place").label(),
            Some("Where it runs: kubernetes-sigs/cluster-api-provider-azure"),
            "named in full, however it is cut"
        );
    });
}

#[gpui_kit::test]
fn tab_reaches_the_settings_after_the_composer(cx: &mut TestAppContext) {
    let (view, cx) = settled(cx, false);
    let order = cx.update(|window, cx| {
        let composer = view.read(cx).composer.clone();
        let mut order: Vec<&str> = Vec::new();
        for _ in 0..8 {
            window.focus_next(cx);
            window.render_frame(cx);
            let stops = [
                ("composer", {
                    let field = gpui_kit::Focusable::focus_handle(composer.read(cx).input().read(cx), cx);
                    Some(field.is_focused(window))
                }),
                ("agent", window.find("agent").focused()),
                ("place", window.find("place").focused()),
                ("worktree", window.find("worktree").focused()),
                ("ask", window.find("ask").focused()),
            ];
            for (name, focused) in stops {
                if focused == Some(true) && order.last() != Some(&name) {
                    order.push(name);
                }
            }
        }
        order
    });
    assert!(
        order.starts_with(&["composer", "agent", "place", "worktree", "ask"]),
        "the composer, then the settings, then the suggestions: {order:?}"
    );
}

/// A wide document (a view's list), without a margin: the content and its edges.
struct Wide;

impl Render for Wide {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            Document::new("wide", "My tasks")
                .wide(true)
                .child(div().id("wide-content").test_support().w_full().h_8()),
        )
    }
}

#[gpui_kit::test]
fn a_wide_document_without_its_margin_keeps_no_gutter(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|_, _| Wide);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let page = window.find("wide").bounds();
        let content = window.find("wide-content").bounds();
        let (left, right) = (content.left() - page.left(), page.right() - content.right());
        assert_eq!(left, right, "the same room on both sides: {left:?} and {right:?}");
    });
}

/// A conversation's start in a column shorter than it.
struct Short {
    composer: Entity<ComposerState>,
}

impl Render for Short {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let composer = Composer::new("short-box", &self.composer, "Message to Claude", "Send", "Stop");
        div().id("short").test_support().h_24().child(
            ConversationStart::new("short-start", "Start a conversation", composer)
                .context_label("Claude reads")
                .context(ContextChip::new("short-chip", "acme/infra#57")),
        )
    }
}

#[gpui_kit::test]
fn a_start_taller_than_its_column_scrolls_from_its_top(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|window, cx| Short {
        composer: cx.new(|cx| ComposerState::new("Ask Claude", window, cx)),
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
        let column = window.find("short").bounds();
        let chip = window.find("short-chip").bounds();
        assert!(
            chip.top() >= column.top(),
            "the first chip is in the column, not above it: {:?} over {:?}",
            chip.top(),
            column.top()
        );
    });
}

/// Two heads: one says only where its tab lives, the other has actions and a state too.
struct Heads;

impl Render for Heads {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tabs = |id: &'static str| TabBar::new(id, "Open").selected(0).tab(Tab::new("acme/widget#42"));
        div()
            .size_full()
            .flex()
            .gap_4()
            .child(div().flex_1().child(
                DocumentHead::new("text-head", tabs("text-tabs")).part(Icon::new(IconName::FolderGit2), "acme/widget"),
            ))
            .child(
                div().flex_1().child(
                    DocumentHead::new("actions-head", tabs("actions-tabs"))
                        .part(Icon::new(IconName::FolderGit2), "acme/widget")
                        .status(AgentStatus::new("actions-state", AgentState::Working, "Working"))
                        .trailing(
                            Button::icon("actions-more", IconName::Ellipsis, "More")
                                .variant(ButtonVariant::Ghost)
                                .size(ControlSize::Sm),
                        ),
                ),
            )
    }
}

#[gpui_kit::test]
fn a_head_keeps_one_height_with_or_without_actions(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|_, _| Heads);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let text = window.find("text-head").bounds().size.height;
        let actions = window.find("actions-head").bounds().size.height;
        assert_eq!(text, actions, "the same height: {text:?} and {actions:?}");
    });
}

/// Two heads: one says where its tab lives, the other nothing (a Settings tab), each over a
/// line of content: the empty one is only its tabs.
struct EmptyHead;

impl Render for EmptyHead {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tabs = |id: &'static str| TabBar::new(id, "Open").selected(0).tab(Tab::new("acme/widget#42"));
        let column = |head: DocumentHead, content: &'static str| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(head)
                .child(div().id(content).test_support().child(Label::new("Content")))
        };
        div()
            .size_full()
            .flex()
            .gap_4()
            .child(column(
                DocumentHead::new("full-head", tabs("full-tabs")).part(Icon::new(IconName::FolderGit2), "acme/widget"),
                "full-content",
            ))
            .child(column(
                DocumentHead::new("empty-head", tabs("empty-tabs")),
                "empty-content",
            ))
    }
}

#[gpui_kit::test]
fn a_head_with_nothing_in_its_row_is_only_its_tabs(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|_, _| EmptyHead);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let row = |head: &str| (gpui_kit::ElementId::from(head.to_owned()), "row");
        assert!(
            window.try_find(row("full-head")).is_some(),
            "a head with parts has its row"
        );
        assert!(
            window.try_find(row("empty-head")).is_none(),
            "one with nothing has none"
        );
        let (full, empty) = (window.find("full-head").bounds(), window.find("empty-head").bounds());
        assert!(
            empty.size.height < full.size.height,
            "it is shorter: {empty:?} and {full:?}"
        );
        // Its tabs, then its rule: the content starts right under them.
        let tabs = window.find("empty-tabs").bounds();
        let content = window.find("empty-content").bounds();
        assert_eq!(content.top(), empty.bottom(), "the content right under the head");
        let hairline = gargouille_ui::tokens::Space::Xxs.rems().to_pixels(window.rem_size());
        assert!(
            empty.bottom() - tabs.bottom() < hairline,
            "the head is its tabs and its rule: {empty:?}, tabs {tabs:?}"
        );
    });
}

/// A document whose margin holds only an item: it links nothing.
struct Alone;

impl Render for Alone {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            Document::new("alone", "acme/widget#42")
                .child(Label::new("The conversation"))
                .margin_item(
                    "acme/widget#42",
                    div().id("alone-item").test_support().child(Label::new("Its facts")),
                ),
        )
    }
}

#[gpui_kit::test]
fn a_margin_without_a_top_starts_with_its_item(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|_, _| Alone);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let margin = window
            .find_all_by_label("acme/widget#42")
            .into_iter()
            .find(|element| element.role() == Some(Role::Complementary))
            .expect("the margin is still a named complementary landmark");
        assert!(
            window.find_all_by_role(Role::Splitter).is_empty(),
            "no rule above the item"
        );
        let item = window.find("alone-item").bounds();
        let gap = item.top() - margin.bounds().top();
        let padding = Space::Md.rems().to_pixels(window.rem_size());
        // Only the item's own padding above it, to the pixel's rounding.
        assert!(
            (f32::from(gap) - f32::from(padding)).abs() < 1.,
            "no strip nor rule above the item: {gap:?} for {padding:?}"
        );
    });
}

/// An item's page whose margin's list comes and goes: the item's own row and one it links, or
/// nothing (the item links nothing).
struct Comes {
    listed: bool,
}

impl Render for Comes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mark = || {
            ItemMark::new(
                gargouille_model::ItemType::PullRequest,
                gargouille_model::ItemState::Open,
                gargouille_ui::samples::GITHUB,
            )
        };
        let item = div().id("comes-item").test_support().child(Label::new("Its facts"));
        let document = Document::new("comes", "acme/widget#42").child(Label::new("The conversation"));
        div().size_full().child(if self.listed {
            document.margin(
                "acme/widget#42",
                div().id("comes-list").test_support().child(
                    LinkedItems::new("comes-linked", "Linked")
                        .item(LinkedItem::new("comes-own", mark(), "acme/widget#42", "Add a cache").selected(true))
                        .item(
                            LinkedItem::new("comes-other", mark(), "acme/widget#7", "Crash on start").relation("fixes"),
                        ),
                ),
                item,
            )
        } else {
            document.margin_item("acme/widget#42", item)
        })
    }
}

#[gpui_kit::test]
fn the_margins_item_is_at_its_top_alone_and_under_a_list_that_comes(cx: &mut TestAppContext) {
    use gargouille_ui::theme::{MAX_TEXT_SIZE, MIN_TEXT_SIZE, set_text_size};
    use gargouille_ui::tokens::{Density, base_font_size};
    use gpui_kit::Pixels;
    for size in [
        Pixels::from(MIN_TEXT_SIZE),
        base_font_size(),
        Pixels::from(MAX_TEXT_SIZE),
    ] {
        for density in [Density::Compact, Density::Comfortable] {
            init(cx);
            cx.update(|cx| {
                gargouille_ui::tokens::set_density(density, cx);
                set_text_size(size, cx);
            });
            let (page, window) = cx.add_window_view(|_, _| Comes { listed: false });
            // The margin's top, the list's bottom and the rule's bounds under it (none without a
            // list), the item's top, and the paddings: under the list (`Sm`) and above the item
            // (`Md`).
            let mut place = |listed: bool| {
                window.update(|_, cx| {
                    page.update(cx, |page, cx| {
                        page.listed = listed;
                        cx.notify();
                    });
                });
                window.update(|window, cx| {
                    window.render_frame(cx);
                    let margin = window
                        .find_all_by_role(Role::Complementary)
                        .into_iter()
                        .next()
                        .expect("the margin is a complementary landmark")
                        .bounds()
                        .top();
                    let list = window.try_find("comes-list").map(|list| list.bounds().bottom());
                    let rule = window
                        .find_all_by_role(Role::Splitter)
                        .into_iter()
                        .next()
                        .map(|rule| rule.bounds());
                    let [sm, md] = [Space::Sm, Space::Md].map(|space| space.rems().to_pixels(window.rem_size()));
                    (margin, list, rule, window.find("comes-item").bounds().top(), sm, md)
                })
            };
            let at = format!("at {size:?}, {density:?}");
            for (moment, listed) in [("before the list", false), ("with the list", true), ("after it", false)] {
                let (margin, list, rule, item, sm, md) = place(listed);
                // To the pixel's rounding.
                let near = |a: gpui_kit::Pixels, b: gpui_kit::Pixels| (f32::from(a) - f32::from(b)).abs() < 1.;
                match (list, rule) {
                    (None, None) => {
                        assert!(!listed, "{moment} {at}: the list is missing");
                        // Only the item's own padding above it.
                        let gap = item - margin;
                        assert!(
                            near(gap, md),
                            "{moment} {at}: the item at the margin's top, {gap:?} for {md:?}"
                        );
                    }
                    (Some(bottom), Some(rule)) => {
                        assert!(listed, "{moment} {at}: a list is drawn though it links nothing");
                        // Pushed down by exactly the list's room: the list, its padding, the rule,
                        // the item's padding.
                        assert!(
                            near(rule.top(), bottom + sm),
                            "{moment} {at}: the rule right under the list, {rule:?} under {bottom:?}"
                        );
                        assert!(
                            near(item, rule.bottom() + md),
                            "{moment} {at}: the item right under the rule, {item:?} under {rule:?}"
                        );
                    }
                    (list, rule) => {
                        panic!("{moment} {at}: a list without its rule or the other way round: {list:?}, {rule:?}")
                    }
                }
            }
        }
    }
}

/// What a session's head says where it runs, each part long: its agent, a repository and a
/// branch with long names.
const LONG_PARTS: [(IconName, &str); 3] = [
    (IconName::Bot, "Claude Code"),
    (IconName::FolderGit2, "podman-desktop/extension-kubernetes-dashboard"),
    (
        IconName::GitBranch,
        "renovate/major-kubernetes-client-node-dependencies",
    ),
];

/// A session's head: `parts`, the agent's state, then the session's actions.
fn session_head(id: &'static str, parts: &[(IconName, &'static str)]) -> DocumentHead {
    let at = |name: &str| gpui_kit::ElementId::Name(format!("{id}-{name}").into());
    let action = |name: &str, icon: IconName, label: &'static str| {
        Button::icon(at(name), icon, label)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
    };
    let tabs = TabBar::new(at("tabs"), "Open")
        .selected(0)
        .tab(Tab::new("Fix the dashboard"));
    parts
        .iter()
        .fold(DocumentHead::new(id, tabs), |head, (icon, text)| {
            head.part(Icon::new(*icon), *text)
        })
        .status(AgentStatus::new(at("state"), AgentState::Working, "Working"))
        .trailing(
            Button::new(at("changes"), "Changes")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .trailing(action("rename", IconName::FilePen, "Rename"))
        .trailing(action("done", IconName::Check, "Mark as done"))
}

/// The same session's head twice, one as narrow as a dialog, one with room for everything.
struct LongHeads;

impl Render for LongHeads {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let head = |id: &'static str| session_head(id, &LONG_PARTS);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().w(gargouille_ui::tokens::Width::Dialog).child(head("narrow")))
            .child(div().w(gargouille_ui::tokens::Width::Page).child(head("wide")))
    }
}

#[gpui_kit::test]
fn long_parts_give_way_to_the_heads_state_and_actions(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|_, _| LongHeads);
    cx.update(|window, cx| {
        window.render_frame(cx);
        let at = |head: &str, name: &str| window.find(gpui_kit::ElementId::Name(format!("{head}-{name}").into()));
        let row = window.find((gpui_kit::ElementId::from("narrow"), "row")).bounds();
        for name in ["state", "changes", "rename", "done"] {
            let (narrow, wide) = (at("narrow", name).bounds(), at("wide", name).bounds());
            assert!(
                narrow.left() >= row.left() && narrow.right() <= row.right(),
                "{name} stays inside the narrow head: {narrow:?} in {row:?}"
            );
            assert_eq!(
                narrow.size.width, wide.size.width,
                "{name} keeps its room in the narrow head"
            );
        }
        // The parts are what gives way: each ends before the state, said whole.
        let state = at("narrow", "state").bounds();
        for (index, (_, text)) in LONG_PARTS.iter().enumerate() {
            let part = window.find(gpui_kit::ElementId::Name(format!("narrow-part-{index}").into()));
            assert!(
                part.bounds().right() <= state.left(),
                "part {index} ends before the state: {:?}, {state:?}",
                part.bounds()
            );
            assert_eq!(part.label(), Some(*text), "part {index} is said whole");
        }
    });
}

/// A session's head as wide as the window, and the least a cut part shows of its text: a letter
/// and the ellipsis.
struct SharedHead {
    parts: Vec<(IconName, &'static str)>,
}

impl Render for SharedHead {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .child(session_head("shared", &self.parts).w_full())
            .child(Label::secondary("W\u{2026}").id("least").flex_shrink_0())
    }
}

/// The widths of the parts' texts in a window `width` wide and as low as the smallest one, and
/// the width of the least a cut part shows.
fn shared(parts: &[(IconName, &'static str)], width: f32, cx: &mut TestAppContext) -> (Vec<Pixels>, Pixels) {
    let count = parts.len();
    let parts = parts.to_vec();
    let (_, cx) = cx.add_window_view(|_, _| SharedHead { parts });
    cx.simulate_resize(gpui_kit::size(Pixels::from(width), Pixels::from(480.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let state = window.find("shared-state").bounds();
        let texts = (0..count)
            .map(|index| {
                let part = gpui_kit::ElementId::Name(format!("shared-part-{index}").into());
                assert!(
                    window.find(part.clone()).bounds().right() <= state.left(),
                    "part {index} ends before the state"
                );
                let text = gpui_kit::ElementId::from((part, "text"));
                window.find((text, "cut")).bounds().size.width
            })
            .collect();
        (texts, window.find("least").bounds().size.width)
    })
}

/// Wide enough for every part of these tests to be whole.
const ROOMY: f32 = 4000.;

/// Two widths that differ by no more than the rounding to pixels.
fn same(a: Pixels, b: Pixels) -> bool {
    (f32::from(a) - f32::from(b)).abs() <= 1.
}

#[gpui_kit::test]
fn a_heads_longest_parts_give_way_first(cx: &mut TestAppContext) {
    init(cx);
    let five = [
        (IconName::Bot, "Claude Code"),
        (IconName::FolderGit2, "acme/widget"),
        (
            IconName::GitBranch,
            "renovate/major-kubernetes-client-node-dependencies",
        ),
        (IconName::GitPullRequest, "Draft"),
        (
            IconName::LayoutDashboard,
            "podman-desktop/extension-kubernetes-dashboard",
        ),
    ];
    let one_long = [
        (IconName::Bot, "Claude Code"),
        (IconName::FolderGit2, "acme/widget"),
        (IconName::GitBranch, LONG_PARTS[2].1),
    ];
    let all_long = [LONG_PARTS[1], LONG_PARTS[2], LONG_PARTS[1]];
    for (name, parts) in [
        ("an agent, a repository, a branch", LONG_PARTS.as_slice()),
        ("one long part", &one_long),
        ("only long parts", &all_long),
        ("five parts", &five),
    ] {
        let (whole, least) = shared(parts, ROOMY, cx);
        for width in [1200., 1000., 848., 700.] {
            let (texts, _) = shared(parts, width, cx);
            // As much for each as for the others, but what a shorter one leaves: a part is whole,
            // or none is longer than it.
            let longest = texts.iter().copied().fold(Pixels::ZERO, Pixels::max);
            for (index, (text, whole)) in texts.iter().zip(&whole).enumerate() {
                let at = format!("{name}, {width} wide, part {index}: {text:?} of {whole:?} in {texts:?}");
                assert!(*text >= least.min(*whole), "shows some of its text; {at}");
                assert!(
                    same(*text, *whole) || same(*text, longest),
                    "is cut only once the longer ones are cut to its length; {at}"
                );
            }
        }
    }
}

#[gpui_kit::test]
fn a_heads_parts_that_fit_are_whole_one_after_the_other(cx: &mut TestAppContext) {
    init(cx);
    let parts = [(IconName::Bot, "Claude Code"), (IconName::FolderGit2, "acme/widget")];
    let (whole, _) = shared(&parts, ROOMY, cx);
    let (texts, _) = shared(&parts, 848., cx);
    assert_eq!(texts, whole, "nothing gives way while everything fits");
    let (_, cx) = cx.add_window_view(|_, _| SharedHead { parts: parts.to_vec() });
    cx.update(|window, cx| {
        window.render_frame(cx);
        let [first, second] = ["shared-part-0", "shared-part-1"].map(|part| window.find(part).bounds());
        let gap = Space::Lg.rems().to_pixels(window.rem_size());
        assert!(
            same(second.left(), first.right() + gap),
            "the second right after the first: {first:?}, {second:?}"
        );
    });
}

/// A page with text in both columns: the reading column's starts lower than the margin's, as a
/// conversation scrolled to its end does.
struct Texts;

impl Render for Texts {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(TextSelectionLayer).child(
            Document::new("doc", "acme/infra!88")
                .child(
                    div()
                        .pt(Space::Xl)
                        .child(Markdown::new("said", "The tests are running.")),
                )
                .margin_item(
                    "acme/infra!88",
                    div()
                        .flex()
                        .flex_col()
                        .gap(Space::Xl)
                        .child(Markdown::new("description", "Open tabs live only in memory."))
                        .child(Markdown::new("wanted", "They come back at start.")),
                ),
        )
    }
}

/// The text selected by a drag from the first of `path` through the others, its button still
/// down. One that never passes over text selects nothing, as with a real pointer.
fn dragged(path: &[Point<Pixels>], cx: &mut VisualTestContext) -> String {
    let (from, to) = (path[0], path[path.len() - 1]);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for at in &path[1..] {
        cx.simulate_mouse_move(*at, MouseButton::Left, Modifiers::none());
    }
    cx.run_until_parked();
    let selected = cx.update(|window, cx| {
        window.render_frame(cx);
        TextSelection::selected_text(window, cx)
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    selected.trim().to_owned()
}

#[gpui_kit::test]
#[expect(
    clippy::disallowed_methods,
    reason = "a test's window and positions, not sizes drawn"
)]
fn a_selection_stays_in_the_column_it_started_in(cx: &mut TestAppContext) {
    init(cx);
    let (_, cx) = cx.add_window_view(|_, _| Texts);
    cx.simulate_resize(gpui_kit::size(px(1400.), px(600.)));
    cx.run_until_parked();
    let bounds = |id: &'static str, cx: &mut VisualTestContext| -> Bounds<Pixels> {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.find(id).bounds()
        })
    };
    let (said, description, wanted) = (bounds("said", cx), bounds("description", cx), bounds("wanted", cx));
    let start = |text: Bounds<Pixels>| point(text.left() + px(1.), text.center().y);
    let end = |text: Bounds<Pixels>| point(text.right() - px(1.), text.center().y);

    // From the conversation, over the margin's text or under all of it.
    let whole = "The tests are running.";
    assert_eq!(dragged(&[start(said), end(wanted)], cx), whole);
    assert_eq!(dragged(&[start(said), point(said.center().x, px(590.))], cx), whole);
    // From the margin, over the conversation: the margin's own texts still select together.
    let they = point(wanted.left() + px(40.), wanted.center().y);
    let across = point(start(said).x, description.center().y);
    let both = dragged(&[they, start(said), across], cx);
    assert_eq!(both, "Open tabs live only in memory.\n\nThey");
    // From the blank beside the conversation: the conversation's text, never the margin's.
    let gutter = point(said.left() - px(8.), said.top());
    assert_eq!(dragged(&[gutter, start(said), end(wanted)], cx), whole);
}
