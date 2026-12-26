//! Stories of how a user finds their way.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, Keystroke, TestSupportExt as _, Window, div, rems, size};

use gargouille_model::{ItemState, ItemType};

use super::{Story, fake};
use crate::samples;
use crate::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use crate::{
    AgentState, AppFrame, Breadcrumb, Button, ButtonVariant, Collapsible, DocumentHead, GroupedList, IconName, InfoTip,
    Island, Item, ItemMark, ItemRow, ItemSize, Kbd, Label, ListBox, ListGroup, PanelHeader, Rail, RailItem,
    RelativeTime, Resizable, SidePanel, Sidebar, SidebarGroup, SidebarItem, Spinner, StatusBar, Tab, TabBar,
    TabVariant, TitleBar, TitleBarMode, Toolbar, ViewSwitch, WindowControlLabels,
};

#[expect(clippy::too_many_lines, reason = "one entry per story, read top to bottom")]
pub(super) fn stories() -> Vec<Story> {
    vec![
        Story {
            component: "TabBar",
            name: "tab-bars",
            size: size(rems(44.), rems(7.5)),
            render: tab_bars,
        },
        Story {
            component: "TabBar",
            name: "tab-status",
            size: size(rems(56.), rems(6.)),
            render: tab_status,
        },
        Story {
            component: "TabBar",
            name: "tabs-many",
            size: size(rems(44.), rems(3.5)),
            render: tabs_many,
        },
        Story {
            component: "TabBar",
            name: "tabs-menu",
            size: size(rems(54.), rems(13.)),
            render: tabs_menu,
        },
        Story {
            component: "SidebarItem",
            name: "sidebar-menu",
            size: size(rems(36.), rems(27.)),
            render: sidebar_menu,
        },
        Story {
            component: "ViewSwitch",
            name: "view-switch",
            size: size(rems(28.), rems(6.5)),
            render: view_switch,
        },
        Story {
            component: "Sidebar",
            name: "sidebar",
            size: size(rems(19.), rems(30.)),
            render: sidebar,
        },
        Story {
            component: "AppFrame",
            name: "app-frame",
            size: size(rems(110.), rems(24.)),
            render: app_frame,
        },
        Story {
            component: "SidePanel",
            name: "side-panel",
            size: size(rems(24.), rems(14.)),
            render: side_panel,
        },
        Story {
            component: "Document",
            name: "document",
            size: size(rems(90.), rems(24.)),
            render: document,
        },
        Story {
            component: "Document",
            name: "document-margin-list-gone",
            size: size(rems(90.), rems(24.)),
            render: |w, cx| margin_comes(false, w, cx),
        },
        Story {
            component: "Document",
            name: "document-margin-list-shown",
            size: size(rems(90.), rems(24.)),
            render: |w, cx| margin_comes(true, w, cx),
        },
        Story {
            component: "Document",
            name: "document-margin-item",
            size: size(rems(90.), rems(24.)),
            render: document_margin_item,
        },
        Story {
            component: "Document",
            name: "document-margin-comment",
            size: size(rems(90.), rems(32.)),
            render: document_margin_comment,
        },
        Story {
            component: "DocumentHead",
            name: "document-head",
            size: size(rems(52.), rems(7.)),
            render: document_head,
        },
        Story {
            component: "DocumentHead",
            name: "document-head-long-parts",
            size: size(rems(52.), rems(7.)),
            render: document_head_long_parts,
        },
        Story {
            component: "DocumentHead",
            name: "document-head-heights",
            size: size(rems(90.), rems(7.)),
            render: document_head_heights,
        },
        Story {
            component: "DocumentHead",
            name: "document-head-empty",
            size: size(rems(90.), rems(10.)),
            render: document_head_empty,
        },
        Story {
            component: "GroupedList",
            name: "grouped-list",
            size: size(rems(30.), rems(14.)),
            render: grouped_list,
        },
        Story {
            component: "GroupedList",
            name: "grouped-list-large",
            size: size(rems(30.), rems(20.)),
            render: grouped_list_large,
        },
        Story {
            component: "ListBox",
            name: "list-box-scrollbar",
            size: size(rems(30.), rems(20.)),
            render: list_box_scrollbar,
        },
        Story {
            component: "ListBox",
            name: "list-box-scrollbar-hover",
            size: size(rems(30.), rems(20.)),
            render: list_box_scrollbar_hover,
        },
        Story {
            component: "ListBox",
            name: "list-box-scrollbar-edge",
            size: size(rems(30.), rems(12.)),
            render: list_box_scrollbar_edge,
        },
        Story {
            component: "ListBox",
            name: "list-box-keyboard",
            size: size(rems(30.), rems(16.)),
            render: list_box_keyboard,
        },
        Story {
            component: "PanelHeader",
            name: "panel-headers",
            size: size(rems(30.), rems(7.)),
            render: panel_headers,
        },
        Story {
            component: "PanelHeader",
            name: "panel-header-status",
            size: size(rems(30.), rems(7.)),
            render: panel_header_status,
        },
        Story {
            component: "PanelHeader",
            name: "panel-header-long-title",
            size: size(rems(24.), rems(4.)),
            render: panel_header_long_title,
        },
        // The pointer resting on the collapse button: its tooltip says its keys.
        Story {
            component: "PanelHeader",
            name: "panel-header-collapse-shortcut",
            size: size(rems(24.), rems(7.)),
            render: panel_header_collapse_shortcut,
        },
        Story {
            component: "Rail",
            name: "rail",
            size: size(rems(6.), rems(26.)),
            render: rail,
        },
        Story {
            component: "RailItem",
            name: "rail-items",
            size: size(rems(16.), rems(5.5)),
            render: rail_items,
        },
        Story {
            component: "SidebarGroup",
            name: "sidebar-group",
            size: size(rems(18.), rems(9.)),
            render: sidebar_group,
        },
        Story {
            component: "SidebarItem",
            name: "sidebar-items",
            size: size(rems(18.), rems(8.)),
            render: sidebar_items,
        },
        Story {
            component: "Breadcrumb",
            name: "breadcrumb",
            size: size(rems(30.), rems(2.5)),
            render: breadcrumb,
        },
        Story {
            component: "Collapsible",
            name: "collapsibles",
            size: size(rems(30.), rems(9.)),
            render: collapsibles,
        },
        Story {
            component: "Toolbar",
            name: "toolbar",
            size: size(rems(44.), rems(3.5)),
            render: toolbar,
        },
        Story {
            component: "TitleBar",
            name: "title-bar",
            size: size(rems(44.), rems(2.5)),
            render: title_bar,
        },
        Story {
            component: "TitleBar",
            name: "title-bar-center",
            size: size(rems(80.), rems(2.5)),
            render: title_bar_center,
        },
        Story {
            component: "TitleBar",
            name: "title-bar-center-narrow",
            size: size(rems(24.), rems(2.5)),
            render: title_bar_center,
        },
        Story {
            component: "TitleBar",
            name: "title-bar-macos",
            size: size(rems(80.), rems(3.5)),
            render: title_bar_macos,
        },
        Story {
            component: "TitleBar",
            name: "title-bar-windows",
            size: size(rems(80.), rems(3.5)),
            render: title_bar_windows,
        },
        Story {
            component: "TitleBar",
            name: "title-bar-slim",
            size: size(rems(80.), rems(3.5)),
            render: title_bar_slim,
        },
        Story {
            component: "StatusBar",
            name: "status-bar",
            size: size(rems(44.), rems(2.5)),
            render: status_bar,
        },
        Story {
            component: "Resizable",
            name: "resizable",
            size: size(rems(44.), rems(8.)),
            render: resizable,
        },
    ]
}

fn count(n: usize) -> impl Fn(&mut Window, &mut App) -> AnyElement {
    move |_, _| {
        Label::new(n.to_string())
            .typography(Typography::Sm)
            .muted(true)
            .into_any_element()
    }
}

/// A session's views, and a list's, small and with icons.
fn view_switch(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(Space::Lg)
        .child(
            ViewSwitch::new("session-view", "Session view")
                .view("Conversation")
                .view("Changes")
                .selected(0),
        )
        .child(
            ViewSwitch::new("list-view", "Show as")
                .view_with_icon("List", IconName::ListChecks)
                .view_with_icon("Board", IconName::LayoutDashboard)
                .selected(1)
                .size(ControlSize::Sm),
        )
        .into_any_element()
}

/// Session tabs saying what their agent does, a dot where their close button is, which shows
/// instead while the tab is hovered or focused: on a GitHub pull request, working (grey, still),
/// chosen; on a GitLab merge request, waiting for you (the attention colour); on a Jira ticket,
/// working, the pointer on it, its close button and its tooltip showing; on its own, nothing.
fn tab_status(_: &mut Window, _: &mut App) -> AnyElement {
    let on = |title: &'static str, item_type, source| {
        Tab::new(title)
            .leading(move |_, _| ItemMark::new(item_type, ItemState::Open, source).into_any_element())
            .on_close("Close this tab", |_, _, _| {})
    };
    TabBar::new("sessions", "Open items")
        .selected(0)
        .tab(on("acme/widget#42", ItemType::PullRequest, samples::GITHUB).status(AgentState::Working, "Working"))
        .tab(
            on("acme/infra!88", ItemType::MergeRequest, samples::GITLAB)
                .status(AgentState::NeedsYou, "Waiting for you"),
        )
        .tab(
            on("OPS-1234", ItemType::Ticket, samples::JIRA)
                .status(AgentState::Working, "Working")
                .tooltip("Working: 2 in the background"),
        )
        .tab(
            Tab::new("Release notes for 1.3")
                .icon(IconName::Bot)
                .on_close("Close this tab", |_, _, _| {}),
        )
        .into_any_element()
}

fn tab_bars(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(
            TabBar::new("editor", "Open items")
                .selected(1)
                .tab(Tab::new("Inbox").icon(IconName::Inbox).suffix(count(12)))
                .tab(
                    Tab::new("acme/widget#42")
                        .icon(IconName::GitPullRequest)
                        .on_close("Close this tab", |_, _, _| {}),
                )
                .tab(
                    Tab::new("KEY-7")
                        .icon(IconName::Ticket)
                        .on_close("Close this tab", |_, _, _| {}),
                )
                .trailing(
                    Button::icon("new-tab", IconName::Plus, "New tab")
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm),
                ),
        )
        .child(
            TabBar::new("views", "Pull request views")
                .variant(TabVariant::Underline)
                .tab(Tab::new("Conversation"))
                .tab(Tab::new("Commits").suffix(count(2)))
                .tab(Tab::new("Checks").suffix(count(34)))
                .tab(Tab::new("Files").suffix(count(7))),
        )
        .into_any_element()
}

/// More open tabs than the bar holds: each keeps its width, the strip scrolls, the chosen
/// twelfth in view, a fade where the strip is cut.
fn tabs_many(_: &mut Window, _: &mut App) -> AnyElement {
    // gargouille's own issues: real, public titles.
    const OPEN: [&str; 14] = [
        "ui: a LabelTag longer than its line is cut with an ellipsis",
        "ui: Select with groups (section headers)",
        "ui: a counts-only diff stat (+N −M)",
        "app: collapse the side panel; remember it",
        "ui: PanelHeader/SidePanel get a collapse button",
        "Side panel: a collapse button",
        "ui: ConversationStart takes an agent picker",
        "Views: the preview's head overflows in a view's tab",
        "Details: an item's changes coloured (+ green, − red)",
        "app: discussion order and composer position",
        "ui: Discussion supports newest-first with the composer on top",
        "ui: Comment folds to one line",
        "Discussion: bots' comments folded by default",
        "app: check menu: Re-run, Open in the browser",
    ];
    OPEN.into_iter()
        .fold(TabBar::new("many", "Open items").selected(11), |bar, title| {
            bar.tab(
                Tab::new(title)
                    .leading(|_, _| {
                        crate::ItemMark::new(ItemType::Issue, ItemState::Open, samples::GITHUB).into_any_element()
                    })
                    .on_close("Close this tab", |_, _, _| {}),
            )
        })
        .trailing(
            Button::icon("many-new-tab", IconName::Plus, "New tab")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .into_any_element()
}

/// The Views place's list, a view's menu open as a right click shows it: the built-in views,
/// the user's searches of podman-desktop/podman-desktop (real and public, their counts as
/// GitHub gave them), github.com's default views.
fn sidebar_menu(window: &mut Window, cx: &mut App) -> AnyElement {
    let view = |id: &'static str, icon, label: &'static str, count: usize| {
        let entry = SidebarItem::new(id, label)
            .icon(icon)
            .count(count)
            .active(id == "menu-built-in-reviews")
            .on_click(|_, _, _| {})
            .context_menu(view_menu);
        // "Bugs" is the one whose menu is open.
        if id == "menu-bugs" { entry.drawn_open() } else { entry }
    };
    let list = GroupedList::new("menu-views-list", "Views")
        .group(fake::rows_of(
            ListGroup::new("menu-built-in", "Built in").open(true),
            move || {
                vec![
                    view("menu-built-in-reviews", IconName::Eye, "Review requests", 0),
                    view("menu-built-in-authored", IconName::GitPullRequest, "Authored by me", 0),
                    view("menu-built-in-assigned", IconName::ListChecks, "Assigned to me", 0),
                ]
            },
        ))
        .group(fake::rows_of(
            ListGroup::new("menu-podman-desktop", "podman-desktop").open(true),
            move || {
                vec![
                    view("menu-bugs", IconName::ListFilter, "Bugs", 17),
                    view("menu-good-first", IconName::ListFilter, "Good first issues", 2),
                    view("menu-help", IconName::ListFilter, "Help wanted", 1),
                ]
            },
        ))
        .group(fake::rows_of(
            ListGroup::new("menu-github", "github.com").open(true),
            move || {
                vec![
                    view("menu-github-mine", IconName::ListFilter, "Open PRs I wrote", 0),
                    view(
                        "menu-github-review",
                        IconName::ListFilter,
                        "Open PRs I'm asked to review",
                        0,
                    ),
                ]
            },
        ));
    div()
        .relative()
        .size_full()
        .child(
            div().w(crate::tokens::Width::Side).h_full().child(
                SidePanel::new("menu-views", "Views")
                    .header(super::frame::panel("menu-views-header", "Views", None, &[], false))
                    .child(list),
            ),
        )
        // Where a right click on "Bugs" opens it, at the pointer.
        .child(
            div()
                .absolute()
                .top(rems(14.))
                .left(rems(6.5))
                .w(rems(13.))
                .child(view_menu(window, cx).preview(window, cx)),
        )
        .into_any_element()
}

/// A view's menu: what the user can do with it.
fn view_menu(_: &mut Window, _: &mut App) -> crate::Menu {
    crate::Menu::new()
        .item(crate::MenuItem::new("Edit view…"))
        .item(crate::MenuItem::new("Duplicate"))
        .item(crate::MenuItem::new("Hide this view"))
        .separator()
        .item(crate::MenuItem::new("Delete view…").destructive())
}

/// A tab's menu, open on the second tab, as a right click shows it.
fn tabs_menu(window: &mut Window, cx: &mut App) -> AnyElement {
    let menu = || {
        crate::Menu::new()
            .item(crate::MenuItem::new("Close"))
            .item(crate::MenuItem::new("Close other tabs"))
            .item(crate::MenuItem::new("Close tabs to the right"))
    };
    let tab = |reference: &'static str, kind: ItemType| {
        Tab::new(reference)
            .leading(move |_, _| crate::ItemMark::new(kind, ItemState::Open, samples::GITHUB).into_any_element())
            .on_close("Close this tab", |_, _, _| {})
            .context_menu(move |_, _| menu())
    };
    div()
        .relative()
        .size_full()
        .child(
            TabBar::new("menu-tabs", "Open items")
                .selected(0)
                .tab(tab("axel7083/gargouille#289", ItemType::Issue))
                .tab(tab("axel7083/gargouille#430", ItemType::PullRequest))
                .tab(tab("axel7083/gargouille#434", ItemType::Issue)),
        )
        .child(
            div()
                .absolute()
                .top(rems(2.5))
                .left(rems(16.))
                .w(rems(15.))
                .child(menu().preview(window, cx)),
        )
        .into_any_element()
}

fn sidebar(_: &mut Window, _: &mut App) -> AnyElement {
    Sidebar::new("nav", "Navigation")
        .header(
            Button::new("workspace", "Work")
                .leading_icon(IconName::Building2)
                .variant(ButtonVariant::Ghost),
        )
        .group(
            SidebarGroup::untitled()
                .item(
                    SidebarItem::new("inbox", "Inbox")
                        .icon(IconName::Inbox)
                        .count(12)
                        .active(true),
                )
                .item(
                    SidebarItem::new("mine", "My pull requests")
                        .icon(IconName::GitPullRequest)
                        .count(3),
                )
                .item(
                    SidebarItem::new("reviews", "Review requests")
                        .icon(IconName::Eye)
                        .count(5),
                )
                .item(SidebarItem::new("later", "Later").icon(IconName::Clock)),
        )
        .group(
            SidebarGroup::new("Feeds")
                .trailing(
                    Button::icon("add-feed", IconName::Plus, "Add a feed")
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm),
                )
                .item(
                    SidebarItem::new("gh", "GitHub notifications")
                        .icon(IconName::Github)
                        .count(8),
                )
                .item(SidebarItem::new("gl", "GitLab to-dos").icon(IconName::Inbox).count(2))
                .item(
                    SidebarItem::new("jira", "Jira: my sprint")
                        .icon(IconName::Ticket)
                        .count(15),
                ),
        )
        .footer(SidebarItem::new("settings", "Settings").icon(IconName::Settings))
        .into_any_element()
}

fn sidebar_items(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(rems(16.))
        .flex()
        .flex_col()
        .gap(Space::Xxs)
        .child(
            SidebarItem::new("active", "Inbox")
                .icon(IconName::Inbox)
                .count(12)
                .active(true),
        )
        .child(SidebarItem::new("idle", "Review requests").icon(IconName::Eye).count(5))
        .child(SidebarItem::new("empty", "Later").icon(IconName::Clock))
        .into_any_element()
}

fn breadcrumb(_: &mut Window, _: &mut App) -> AnyElement {
    Breadcrumb::new("where", "Location")
        .link("Work", |_, _, _| {})
        .link("acme/widget", |_, _, _| {})
        .current("#42")
        .into_any_element()
}

fn collapsibles(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(
            Collapsible::new("checks", "Checks")
                .count(34)
                .open(true)
                .trailing(Label::new("1 failed").typography(Typography::Sm).muted(true))
                .content(
                    div()
                        .px(Space::Xl)
                        .py(Space::Xs)
                        .child(Label::new("lint · test · smoke · visual").muted(true)),
                ),
        )
        .child(Collapsible::new("reviews", "Reviews").count(3))
        .child(Collapsible::new("files", "Files").count(7))
        .into_any_element()
}

fn toolbar(_: &mut Window, _: &mut App) -> AnyElement {
    Toolbar::new("list-tools", "List")
        .start(
            Button::new("filter", "Filter")
                .leading_icon(IconName::Settings2)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .start(
            Button::new("sort", "Updated")
                .leading_icon(IconName::ArrowDown)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .end(
            Button::icon("refresh", IconName::RefreshCw, "Refresh")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .end(
            Button::icon("more", IconName::Ellipsis, "More")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .into_any_element()
}

/// The window buttons' names, in English.
pub(super) fn window_control_labels() -> WindowControlLabels {
    WindowControlLabels {
        minimize: "Minimise".into(),
        maximize: "Maximise".into(),
        restore: "Restore".into(),
        close: "Close".into(),
    }
}

fn title_bar(_: &mut Window, _: &mut App) -> AnyElement {
    TitleBar::new("window-bar", "Gargouille", window_control_labels())
        .mode(TitleBarMode::ClientSide)
        .into_any_element()
}

/// A search field in the middle of the bar, centred between its ends; narrow, it gives way.
/// Where the app decorates the window (Linux).
fn title_bar_center(window: &mut Window, cx: &mut App) -> AnyElement {
    title_bar_in(TitleBarMode::ClientSide, window, cx)
}

/// On macOS: room for the system's traffic lights at the left, then the title.
fn title_bar_macos(window: &mut Window, cx: &mut App) -> AnyElement {
    title_bar_in(TitleBarMode::MacOs, window, cx)
}

/// On Windows: the app's icon and the title, the caption buttons at the right.
fn title_bar_windows(window: &mut Window, cx: &mut App) -> AnyElement {
    title_bar_in(TitleBarMode::Windows, window, cx)
}

/// Where the system decorates the window (KDE, Sway): a slim strip, only its middle.
fn title_bar_slim(window: &mut Window, cx: &mut App) -> AnyElement {
    title_bar_in(TitleBarMode::Slim, window, cx)
}

/// The bar in `mode`, a search field in its middle.
fn title_bar_in(mode: TitleBarMode, window: &mut Window, cx: &mut App) -> AnyElement {
    let search = window.use_keyed_state("title-bar-search", cx, |window, cx| {
        crate::InputState::new(window, cx).placeholder("Search commands and items")
    });
    TitleBar::new("window-bar", "Gargouille", window_control_labels())
        .mode(mode)
        .center(
            crate::Input::new("title-bar-search-field", &search, "Search commands and items")
                .leading_icon(IconName::Search)
                .size(crate::tokens::ControlSize::Sm)
                .w(crate::tokens::Width::Reading.rems())
                .max_w_full(),
        )
        .into_any_element()
}

fn status_bar(_: &mut Window, _: &mut App) -> AnyElement {
    StatusBar::new("status", "Status")
        .start(
            Label::new("Synced 2 minutes ago")
                .typography(Typography::Sm)
                .muted(true),
        )
        .start(Label::new("659 items").typography(Typography::Sm).muted(true))
        .end(Label::new("2 need you").typography(Typography::Sm).muted(true))
        .into_any_element()
}

fn resizable(_: &mut Window, _: &mut App) -> AnyElement {
    Resizable::horizontal("panes")
        .panel(
            Some(crate::tokens::Width::Sidebar),
            div().size_full().p(Space::Sm).child(Label::new("A list").muted(true)),
        )
        .panel(
            None,
            div()
                .size_full()
                .p(Space::Sm)
                .child(Label::new("What it opens").muted(true)),
        )
        .into_any_element()
}

/// A group on its own, as a side panel lists its sections: one tab stop, the arrows within.
fn sidebar_group(_: &mut Window, _: &mut App) -> AnyElement {
    SidebarGroup::untitled()
        .id("sections")
        .item(
            SidebarItem::new("section-connections", "Connections")
                .icon(IconName::Inbox)
                .active(true)
                .on_click(|_, _, _| {}),
        )
        .item(
            SidebarItem::new("section-agents", "Agents")
                .icon(IconName::Bot)
                .on_click(|_, _, _| {}),
        )
        .item(
            SidebarItem::new("section-appearance", "Appearance")
                .icon(IconName::Palette)
                .on_click(|_, _, _| {}),
        )
        .into_any_element()
}

fn rail(_: &mut Window, _: &mut App) -> AnyElement {
    Rail::new("rail", "Places")
        .item(RailItem::new("inbox", IconName::Inbox, "Inbox").active(true).dot(true))
        .item(RailItem::new("agents", IconName::Bot, "Agents").dot(true))
        .item(RailItem::new("tasks", IconName::ListChecks, "Tasks"))
        .item(RailItem::new("views", IconName::LayoutDashboard, "Views"))
        .bottom(RailItem::new("settings", IconName::Settings, "Settings"))
        .into_any_element()
}

fn rail_items(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .gap(Space::Sm)
        .children(
            [
                RailItem::new("active", IconName::Inbox, "Inbox").active(true),
                RailItem::new("waiting", IconName::Bot, "Agents").dot(true),
                RailItem::new("idle", IconName::ListChecks, "Tasks"),
            ]
            .map(|item| div().w(crate::tokens::Width::Rail).child(item)),
        )
        .into_any_element()
}

fn panel_headers(_: &mut Window, _: &mut App) -> AnyElement {
    let header = |id: &'static str, show: bool| {
        PanelHeader::new(id, "Inbox")
            .count(5)
            .action(
                Button::icon((id, 1usize), IconName::Search, "Search")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
            )
            .action(
                Button::icon((id, 2usize), IconName::ChevronsUpDown, "Fold all")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
            )
            .on_collapse("Hide the inbox", |_, _, _| {})
            .show_actions(show)
    };
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        // At rest, then as the pointer over the panel shows it.
        .child(Island::new("at-rest", "At rest").child(header("rest", false)))
        .child(Island::new("hovered", "Hovered").child(header("hover", true)))
        .into_any_element()
}

/// A panel titled longer than its width (a view named after a repository): the title gives way,
/// cut at its end, and its count and actions keep their room.
fn panel_header_long_title(_: &mut Window, _: &mut App) -> AnyElement {
    Island::new("long-title", "Hovered")
        .child(
            PanelHeader::new(
                "long-title-header",
                "Review requests on podman-desktop/extension-kubernetes-dashboard",
            )
            .count(12)
            .action(
                Button::icon("long-title-search", IconName::Search, "Search")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
            )
            .on_collapse("Hide the view", |_, _, _| {})
            .show_actions(true),
        )
        .into_any_element()
}

/// Briefs being written: the spinner after the count shows at rest, when the actions do not.
fn panel_header_status(_: &mut Window, _: &mut App) -> AnyElement {
    let header = |id: &'static str, show: bool| {
        PanelHeader::new(id, "Inbox")
            .count(34)
            .status(Spinner::new((ElementId::from(id), "writing"), "Writing briefs · 12 of 34").size(ControlSize::Sm))
            .action(
                Button::icon((id, 1usize), IconName::Search, "Search")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
            )
            .on_collapse("Hide the inbox", |_, _, _| {})
            .show_actions(show)
    };
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .child(Island::new("status-at-rest", "At rest").child(header("status-rest", false)))
        .child(Island::new("status-hovered", "Hovered").child(header("status-hover", true)))
        .into_any_element()
}

gpui_kit::actions!(
    stories,
    [
        /// Hides the story's panel: bound to Ctrl+B for the stories ([`super::bind_keys`]), as the
        /// app binds its own.
        HidePanel
    ]
);

/// The key context the stories' keys are bound in.
pub(super) const STORY_KEYS: &str = "Story";

/// The collapse button, the pointer resting on it: its tooltip names it, then the keys that do
/// the same.
fn panel_header_collapse_shortcut(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(crate::tokens::Width::Side)
        .child(
            PanelHeader::new("collapse-keys", "Inbox")
                .count(5)
                .on_collapse("Hide the inbox", |_, _, _| {})
                .collapse_shortcut(&HidePanel, Some(STORY_KEYS))
                .show_actions(true),
        )
        .into_any_element()
}

fn placeholder(text: &'static str) -> gpui_kit::Div {
    div().p(Space::Md).child(Label::new(text).muted(true))
}

fn app_frame(_: &mut Window, _: &mut App) -> AnyElement {
    AppFrame::new("frame")
        .rail(
            Rail::new("frame-rail", "Places")
                .item(RailItem::new("frame-inbox", IconName::Inbox, "Inbox").active(true))
                .item(RailItem::new("frame-agents", IconName::Bot, "Agents")),
        )
        .left(
            SidePanel::new("frame-left", "Inbox")
                .header(PanelHeader::new("frame-left-header", "Inbox").count(5))
                .child(placeholder("The place's list")),
        )
        .center(
            Island::new("frame-center", "Open")
                .size_full()
                .child(placeholder("What is open, in tabs")),
        )
        .status(StatusBar::new("frame-status", "Status").start(Label::new("Synced").muted(true)))
        .into_any_element()
}

fn side_panel(_: &mut Window, _: &mut App) -> AnyElement {
    SidePanel::new("panel", "Inbox")
        .header(
            PanelHeader::new("panel-header", "Inbox")
                .count(5)
                .action(
                    Button::icon("panel-search", IconName::Search, "Search")
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm),
                )
                .on_collapse("Hide the inbox", |_, _, _| {})
                .show_actions(true),
        )
        .child(placeholder("Its content scrolls under the header."))
        .into_any_element()
}

/// A page: the reading column, the margin beside it, the linked items on top of it.
fn document(_: &mut Window, _: &mut App) -> AnyElement {
    let tabs = TabBar::new("doc-tabs", "Open items").selected(0).tab(
        Tab::new("acme/infra!88")
            .icon(IconName::GitPullRequest)
            .on_close("Close acme/infra!88", |_, _, _| {}),
    );
    let linked = crate::LinkedItems::new("doc-linked", "Linked")
        .item(
            crate::LinkedItem::new(
                "doc-l-42",
                crate::ItemMark::new(ItemType::PullRequest, ItemState::Open, samples::GITHUB),
                "acme/widget#42",
                "Add a cache in front of the notifications reader",
            )
            .relation("needs")
            .selected(true),
        )
        .item(
            crate::LinkedItem::new(
                "doc-l-1288",
                crate::ItemMark::new(ItemType::Ticket, ItemState::Open, samples::JIRA),
                "KEY-1288",
                "Release the extension for the 1.3 stream",
            )
            .relation("part of"),
        );
    crate::Document::new("doc", "acme/infra!88")
        .head(
            DocumentHead::new("doc-head", tabs)
                .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/infra"),
        )
        .margin(
            "Linked to acme/infra!88",
            div().px(Space::Xs).child(linked),
            div()
                .flex()
                .flex_col()
                .gap(Space::Xs)
                .child(
                    Label::new("Add a cache in front of the notifications reader")
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD),
                )
                .child(Label::secondary("Ada Lovelace wants to merge 3 commits into main")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(Space::Sm)
                .pt(Space::Lg)
                .child(Label::new(
                    "The reading column: the conversation, at most 80 characters a line.",
                ))
                .child(Label::secondary(
                    "The margin beside it holds what the open tab links, and the chosen one.",
                )),
        )
        .into_any_element()
}

/// A page whose item links nothing: its margin holds only the item, from the margin's top, with
/// no empty strip nor rule above it.
fn document_margin_item(_: &mut Window, _: &mut App) -> AnyElement {
    let tabs = TabBar::new("alone-tabs", "Open items").selected(0).tab(
        Tab::new("acme/widget#42")
            .icon(IconName::GitPullRequest)
            .on_close("Close acme/widget#42", |_, _, _| {}),
    );
    crate::Document::new("alone", "acme/widget#42")
        .head(
            DocumentHead::new("alone-head", tabs)
                .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/widget"),
        )
        .margin_item(
            "acme/widget#42",
            div()
                .flex()
                .flex_col()
                .gap(Space::Xs)
                .child(
                    Label::new("Add a cache in front of the notifications reader")
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD),
                )
                .child(Label::secondary("Ada Lovelace wants to merge 3 commits into main")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(Space::Sm)
                .pt(Space::Lg)
                .child(Label::new("The reading column: the conversation."))
                .child(Label::secondary(
                    "The item links nothing: the margin starts with the item itself.",
                )),
        )
        .into_any_element()
}

/// A page whose margin was brought to a comment, taller than it is: its first line at the top, under
/// the linked items, what is over it scrolled away. Nothing around the comment is cut.
fn document_margin_comment(window: &mut Window, cx: &mut App) -> AnyElement {
    let pointed = window.use_keyed_state("margin-comment", cx, |_, _| {
        let scroll = crate::RegionScroll::new();
        scroll.reveal("at-long");
        (scroll, crate::Highlight::new())
    });
    let (scroll, highlight) = pointed.read(cx).clone();
    let comment = |id: &'static str, author: &'static str, body: &'static str| {
        crate::Comment::new(id, author)
            .size(ControlSize::Sm)
            .time(RelativeTime::new(format!("{id}-time"), "14h", "9 December 2026, 21:10"))
            .body(crate::Markdown::new(format!("{id}-body"), body))
    };
    let linked = crate::LinkedItems::new("at-linked", "Linked").item(
        crate::LinkedItem::new(
            "at-own",
            ItemMark::new(ItemType::PullRequest, ItemState::Open, samples::GITHUB),
            "acme/widget#42",
            "Add a cache in front of the notifications reader",
        )
        .relation("needs")
        .selected(true),
    );
    let long = comment("at-long", "Ada Lovelace", super::items::LONG_COMMENT)
        .highlighted(&highlight, "The comment the link leads to");
    crate::Document::new("at", "acme/infra!88")
        .margin_scroll(&scroll)
        .margin(
            "Linked to acme/infra!88",
            div().px(Space::Xs).child(linked),
            div()
                .flex()
                .flex_col()
                .gap(Space::Md)
                .child(comment("at-first", "Grace Hopper", super::items::LONG_COMMENT))
                .child(scroll.target("at-long", long))
                .child(comment("at-last", "Grace Hopper", "Merging once the checks pass.")),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .pt(Space::Lg)
                .child(Label::new("The findings are in a comment of acme/widget#42.")),
        )
        .into_any_element()
}

/// An item's page whose margin's list comes (`listed`) or goes: the list takes its own room and
/// pushes the item down; without it, the item starts at the margin's top.
fn margin_comes(listed: bool, _: &mut Window, _: &mut App) -> AnyElement {
    let tabs = TabBar::new("comes-tabs", "Open items").selected(0).tab(
        Tab::new("acme/widget#42")
            .icon(IconName::GitPullRequest)
            .on_close("Close acme/widget#42", |_, _, _| {}),
    );
    let mark = |item_type| crate::ItemMark::new(item_type, ItemState::Open, samples::GITHUB);
    let item = div()
        .flex()
        .flex_col()
        .gap(Space::Xs)
        .child(
            Label::new("Add a cache in front of the notifications reader").font_weight(gpui_kit::FontWeight::SEMIBOLD),
        )
        .child(Label::secondary("Ada Lovelace wants to merge 3 commits into main"));
    let document = crate::Document::new("comes", "acme/widget#42")
        .head(
            DocumentHead::new("comes-head", tabs)
                .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/widget"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(Space::Sm)
                .pt(Space::Lg)
                .child(Label::new("The reading column: the conversation."))
                .child(Label::secondary(if listed {
                    "A linked item came: the list takes its room and pushes the item down."
                } else {
                    "It links nothing: the item starts at the margin's top."
                })),
        );
    if listed {
        document.margin(
            "Linked to acme/widget#42",
            div().px(Space::Xs).child(
                crate::LinkedItems::new("comes-linked", "Linked")
                    .item(
                        crate::LinkedItem::new(
                            "comes-own",
                            mark(ItemType::PullRequest),
                            "acme/widget#42",
                            "Add a cache in front of the notifications reader",
                        )
                        .selected(true),
                    )
                    .item(
                        crate::LinkedItem::new("comes-fixes", mark(ItemType::Issue), "acme/widget#7", "Crash on start")
                            .relation("fixes"),
                    ),
            ),
            item,
        )
    } else {
        document.margin_item("acme/widget#42", item)
    }
    .into_any_element()
}

fn document_head(_: &mut Window, _: &mut App) -> AnyElement {
    let tabs = TabBar::new("head-tabs", "Open items")
        .selected(0)
        .tab(
            Tab::new("acme/infra!88")
                .icon(IconName::GitPullRequest)
                .on_close("Close acme/infra!88", |_, _, _| {}),
        )
        .tab(
            Tab::new("Sprint 12")
                .icon(IconName::LayoutDashboard)
                .on_close("Close Sprint 12", |_, _, _| {}),
        );
    Island::new("head-island", "Open")
        .size_full()
        .child(
            DocumentHead::new("head", tabs)
                .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/infra")
                .part(
                    gpui_kit::component::Icon::new(IconName::GitBranch),
                    "update-1.3.x-files → 1.3.x",
                ),
        )
        .into_any_element()
}

/// A session's head in a narrow centre: its agent, a repository and a branch with long names
/// give way to its state and its actions, which keep their room, each part cut in its middle.
fn document_head_long_parts(_: &mut Window, _: &mut App) -> AnyElement {
    let tabs = TabBar::new("long-head-tabs", "Open items").selected(0).tab(
        Tab::new("Update the Kubernetes client")
            .icon(IconName::Bot)
            .on_close("Close Update the Kubernetes client", |_, _, _| {}),
    );
    let view = |id: &'static str, icon: IconName, label: &'static str, selected: bool| {
        Button::new(id, label)
            .leading_icon(icon)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .selected(selected)
    };
    let action = |id: &'static str, icon, label: &'static str| {
        Button::icon(id, icon, label)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
    };
    Island::new("long-head-island", "Open")
        .size_full()
        .child(
            DocumentHead::new("long-head", tabs)
                .part(gpui_kit::component::Icon::new(IconName::Bot), "Claude Code")
                .part(
                    gpui_kit::component::Icon::new(IconName::FolderGit2),
                    "podman-desktop/extension-kubernetes-dashboard",
                )
                .part(
                    gpui_kit::component::Icon::new(IconName::GitBranch),
                    "renovate/major-kubernetes-client-node-dependencies",
                )
                .status(crate::AgentStatus::new(
                    "long-head-state",
                    crate::AgentState::Idle,
                    "Idle",
                ))
                .trailing(view(
                    "long-head-conversation",
                    IconName::MessageCircle,
                    "Conversation",
                    true,
                ))
                .trailing(view("long-head-changes", IconName::FileDiff, "Changes", false))
                .trailing(action("long-head-push", IconName::ArrowUp, "Push"))
                .trailing(action("long-head-rename", IconName::FilePen, "Rename"))
                .trailing(action("long-head-done", IconName::Check, "Mark as done")),
        )
        .into_any_element()
}

/// Two heads side by side, the same height: one says only where its tab lives; the other, once
/// a session started, has the agent's state and the session's actions too.
fn document_head_heights(_: &mut Window, _: &mut App) -> AnyElement {
    let tabs = |id: &'static str| {
        TabBar::new(id, "Open items").selected(0).tab(
            Tab::new("acme/widget#42")
                .icon(IconName::GitPullRequest)
                .on_close("Close acme/widget#42", |_, _, _| {}),
        )
    };
    let action = |id: &'static str, icon, label: &'static str| {
        Button::icon(id, icon, label)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
    };
    let island = |id: &'static str, head: DocumentHead| Island::new(id, "Open").flex_1().h_full().child(head);
    div()
        .size_full()
        .flex()
        .gap(Space::Md)
        .child(island(
            "heights-text",
            DocumentHead::new("heights-text-head", tabs("heights-text-tabs"))
                .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/widget"),
        ))
        .child(island(
            "heights-actions",
            DocumentHead::new("heights-actions-head", tabs("heights-actions-tabs"))
                .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/widget")
                .status(crate::AgentStatus::new(
                    "heights-state",
                    crate::AgentState::Working,
                    "Working",
                ))
                .trailing(action("heights-done", IconName::Check, "Mark as done"))
                .trailing(action("heights-close", IconName::Close, "Close the session")),
        ))
        .into_any_element()
}

/// Two heads side by side: an item's tab says where it lives; a Settings tab has nothing to say,
/// so its head is only its tabs and its rule, and its content starts right under them.
fn document_head_empty(_: &mut Window, _: &mut App) -> AnyElement {
    let page = |id: &'static str, head: DocumentHead, content: &'static str| {
        Island::new(id, "Open")
            .flex_1()
            .h_full()
            .child(head)
            .child(div().px(Space::Lg).pt(Space::Lg).child(Label::new(content)))
    };
    div()
        .size_full()
        .flex()
        .gap(Space::Md)
        .child(page(
            "empty-head-item",
            DocumentHead::new(
                "item-head",
                TabBar::new("item-head-tabs", "Open items").selected(0).tab(
                    Tab::new("acme/widget#42")
                        .icon(IconName::GitPullRequest)
                        .on_close("Close acme/widget#42", |_, _, _| {}),
                ),
            )
            .part(gpui_kit::component::Icon::new(IconName::FolderGit2), "acme/widget"),
            "The item's conversation starts here.",
        ))
        .child(page(
            "empty-head-settings",
            DocumentHead::new(
                "empty-head",
                TabBar::new("empty-head-tabs", "Open items").selected(0).tab(
                    Tab::new("Connections")
                        .icon(IconName::Plug)
                        .on_close("Close Connections", |_, _, _| {}),
                ),
            ),
            "The settings start right under the tabs.",
        ))
        .into_any_element()
}

/// A long virtual list, its scrollbar always shown (as it is while the list scrolls): as long as
/// the whole list, measured or not, drawn over the rows' end, beside their facts.
fn list_box_scrollbar(_: &mut Window, _: &mut App) -> AnyElement {
    scrollbar_list().into_any_element()
}

/// [`list_box_scrollbar`], the pointer on its scrollbar (`scrollbar-probe`, a mark on its thumb
/// that takes no pointer): its thumb wider, over the rows' end.
fn list_box_scrollbar_hover(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .relative()
        .size_full()
        .child(scrollbar_list())
        .child(
            div()
                .id("scrollbar-probe")
                .test_support()
                .absolute()
                .top_0()
                .right_0()
                .w(Space::Xxs)
                .h(Space::Xl),
        )
        .into_any_element()
}

/// The long list of [`list_box_scrollbar`].
fn scrollbar_list() -> ListBox {
    const ROWS: usize = 400;
    ListBox::new("scrollbar-list", "Inbox")
        .size_full()
        .scrollbar_mode(ScrollbarMode::Always)
        .rows(ROWS, |at, _, _| {
            let number = 900 - at;
            div().px(Space::Xs).when(at > 0, |row| row.pt(Space::Xxs)).child(
                ItemRow::new(
                    ("scrollbar", at),
                    ItemType::Issue,
                    ItemState::Open,
                    format!("Flaky test in the notifications reader, run {number}"),
                )
                .source(samples::GITHUB)
                .reference(format!("acme/widget#{number}"))
                .meta("mentioned")
                .comments(3, "3 comments")
                .time(RelativeTime::new(("scrollbar-time", at), "2h", "2 December 2026"))
                .selected(at == 1),
            )
        })
}

/// Options reaching the list's edges, as a palette's do, a key at their end: the scrollbar,
/// always shown, is drawn in the side an option keeps clear, over the selected one's highlight,
/// and hides none of its key.
fn list_box_scrollbar_edge(_: &mut Window, _: &mut App) -> AnyElement {
    const ROWS: usize = 40;
    ListBox::new("scrollbar-edge", "Commands")
        .size_full()
        .scrollbar_mode(ScrollbarMode::Always)
        .rows(ROWS, |at, _, _| {
            const KEYS: [&str; 9] = [
                "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9",
            ];
            Item::new(("scrollbar-edge", at))
                .w_full()
                .size(ItemSize::Xs)
                .option()
                .selected(at == 1)
                .title(format!("Open tab {}", at + 1))
                .value_element(Kbd::new(
                    ("scrollbar-edge-key", at),
                    Keystroke::parse(KEYS[at % KEYS.len()]).expect("a keystroke"),
                ))
        })
        .into_any_element()
}

/// A grouped list with the keyboard's focus: the selected row, the one its keys are on, shows the
/// focus ring.
fn list_box_keyboard(_: &mut Window, _: &mut App) -> AnyElement {
    let row = |id: &'static str, item_type, title: &'static str, reference: &'static str, meta: &'static str| {
        ItemRow::new(id, item_type, ItemState::Open, title)
            .source(samples::GITHUB)
            .reference(reference)
            .meta(meta)
    };
    GroupedList::new("keyboard-list", "Inbox")
        .group(fake::rows_of(
            ListGroup::new("keyboard-needs-you", "Needs you").count(3).open(true),
            move || {
                vec![
                    row(
                        "keyboard-1",
                        ItemType::PullRequest,
                        "Add a cache in front of the notifications reader",
                        "acme/widget#42",
                        "review requested",
                    ),
                    row(
                        "keyboard-2",
                        ItemType::Issue,
                        "Crash on start when the keychain is locked",
                        "acme/widget#7",
                        "mentioned",
                    )
                    .selected(true)
                    .highlighted(true),
                    row(
                        "keyboard-3",
                        ItemType::PullRequest,
                        "Read notifications in pages",
                        "acme/widget#40",
                        "authored",
                    ),
                ]
            },
        ))
        .group(ListGroup::new("keyboard-dismissed", "Dismissed").count(2))
        .into_any_element()
}

/// A group of 10 000 rows: only those in view are drawn.
fn grouped_list_large(_: &mut Window, _: &mut App) -> AnyElement {
    const ROWS: usize = 10_000;
    let row = |at: usize, _: &mut Window, _: &mut App| {
        let number = 20_000 - at;
        ItemRow::new(
            ("large", at),
            ItemType::PullRequest,
            ItemState::Open,
            format!("Bump the lockfile, run {number}"),
        )
        .source(samples::GITHUB)
        .reference(format!("acme/widget#{number}"))
        .meta("review requested")
        .selected(at == 2)
    };
    GroupedList::new("large-list", "Inbox")
        .group(
            ListGroup::new("large-needs-you", "Needs you")
                .count(ROWS)
                .open(true)
                .rows(ROWS, row),
        )
        .group(ListGroup::new("large-dismissed", "Dismissed").count(2))
        .into_any_element()
}

fn grouped_list(_: &mut Window, _: &mut App) -> AnyElement {
    let entry = |id: &'static str, label: &'static str, count: usize| {
        SidebarItem::new(id, label).icon(IconName::Inbox).count(count)
    };
    GroupedList::new("grouped", "Inbox")
        .group(fake::rows_of(
            ListGroup::new("open-group", "Needs you").count(2).open(true),
            move || {
                vec![
                    entry("g-1", "Add the 1.3 release files", 0),
                    entry("g-2", "Update the pipeline references", 0),
                ]
            },
        ))
        .group(ListGroup::new("empty-group", "For your information").count(0))
        .group(
            ListGroup::new("closed-group", "Dismissed")
                .count(2)
                .show_focus(true)
                .after_count(|_, _| InfoTip::new("closed-info", "1 of them ruled out by your rules"))
                .trailing(|_, _| Label::new("last 7 days").muted(true)),
        )
        .into_any_element()
}
