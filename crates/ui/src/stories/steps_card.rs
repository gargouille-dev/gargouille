//! A [`StepsCard`]: a session's start (#910). Alone in each of its states, then in the whole
//! window, as the app shows it.
//!
//! The user's message is in the chat at once, its start on a card under it, every step from the
//! first moment; Send is off until the session started. Once started, the card is one line above
//! the agent's turn. Failed or stopped, the start is where the message was written again: the
//! message back in the composer, the settings under it, the card above saying what happened.
//!
//! Nothing here is wired. Real public data: tokio-rs/tokio#8870; what the agent says is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gargouille_model::{ItemState, ItemType};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Window, div, rems, size};

use super::Story;
use super::fake::{column, rows_of, tool};
use crate::samples;
use crate::tokens::{ControlSize, Space, Tone, Width};
use crate::{
    AgentState, AgentStatus, AppFrame, Author, Button, ButtonVariant, CardStep, Composer, ComposerState,
    ConversationStart, DescriptionList, Document, DocumentHead, DropdownMenu, GroupedList, IconName, ItemMark, ItemRow,
    Label, LineStatus, LinkedItem, LinkedItems, ListGroup, Markdown, Marker, Menu, MenuItem, Message, PanelHeader,
    Rail, RailItem, RelativeTime, SessionSetting, SidePanel, SourceMark, StatusBar, StepsCard, Tab, TabBar, TabVariant,
    TitleBar, TitleBarMode, Trace, TraceLine,
};

const REFERENCE: &str = "tokio-rs/tokio#8870";
const TITLE: &str = "rt: handle panicking LocalSet waker in wake_by_val";
const PROMPT: &str = "Review the changes. Is there another path where a waker that panics still leaks a reference?";
/// What git says when the network is down, as the app shows it (`git.error.git`).
const REASON: &str = "Git: fatal: unable to access 'https://github.com/tokio-rs/tokio.git/': Could not resolve \
                      host: github.com";
const LEFT: &str = "What was cloned so far was removed.";

/// The user's window, 1707 by 960 px, in rems at the base.
fn window_size() -> gpui_kit::Size<gpui_kit::Rems> {
    size(rems(1707. / 14.), rems(960. / 14.))
}

/// The smallest window the app has.
fn small_window() -> gpui_kit::Size<gpui_kit::Rems> {
    size(rems(848. / 14.), rems(480. / 14.))
}

pub(super) fn stories() -> Vec<Story> {
    let card = |component, name, height, render| Story {
        component,
        name,
        size: size(rems(48.), rems(height)),
        render,
    };
    let window = |name, size, render| Story {
        component: "Mockup",
        name,
        size,
        render,
    };
    vec![
        // Running, over and folded, over and open, failed, stopped.
        card("StepsCard", "steps-card", 53., |_, _| {
            column()
                .gap(Space::Md)
                .child(steps_card("starting", At::Starting))
                .child(steps_card("started", At::Started))
                .child(steps_card("open", At::Open))
                .child(steps_card("failed", At::Failed))
                .child(steps_card("stopped", At::Stopped))
                .into_any_element()
        }),
        // Its header focused from the keyboard, then its action.
        card("StepsCard", "steps-card-focused", 17., |_, _| {
            steps_card("start", At::Starting).into_any_element()
        }),
        card("StepsCard", "steps-card-action-focused", 17., |_, _| {
            steps_card("start", At::Starting).into_any_element()
        }),
        // Long words in a narrow column: a step is cut, why it failed is whole.
        Story {
            component: "CardStep",
            name: "card-steps-narrow",
            size: size(rems(22.), rems(18.)),
            render: narrow_steps,
        },
        window("session-starting", window_size(), |w, cx| page(At::Starting, w, cx)),
        window("session-started", window_size(), |w, cx| page(At::Started, w, cx)),
        window("session-started-open", window_size(), |w, cx| page(At::Open, w, cx)),
        window("session-start-failed", window_size(), |w, cx| page(At::Failed, w, cx)),
        window("session-start-stopped", window_size(), |w, cx| page(At::Stopped, w, cx)),
        window("session-starting-small-window", small_window(), |w, cx| {
            page(At::Starting, w, cx)
        }),
        window("session-start-failed-small-window", small_window(), |w, cx| {
            page(At::Failed, w, cx)
        }),
    ]
}

/// Where the start stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// Its repository is being cloned.
    Starting,
    /// The agent answered.
    Started,
    /// The agent answered, the card opened by the user.
    Open,
    /// The clone failed.
    Failed,
    /// The user stopped it while it cloned.
    Stopped,
}

impl At {
    /// The agent runs.
    fn started(self) -> bool {
        matches!(self, Self::Started | Self::Open)
    }

    /// Back where the message was written.
    fn over(self) -> bool {
        matches!(self, Self::Failed | Self::Stopped)
    }
}

/// The steps as the app does them: the item's repository looked for among the user's clones,
/// cloned when it is not one of them, the item read for the agent, the worktree made (its branch
/// fetched first), the agent started and its session opened. None to come once it is over.
fn steps(at: At) -> Vec<CardStep> {
    let done = |id: &'static str, said: &'static str, took: &'static str| {
        CardStep::new(id, said, LineStatus::Done, "done").time(took)
    };
    let to_come = |id: &'static str, said: &'static str| CardStep::new(id, said, LineStatus::Pending, "to do");
    let looked = done("look", "Looked for a clone of tokio-rs/tokio", "1s");
    match at {
        At::Starting => vec![
            looked,
            CardStep::new("clone", "Cloning tokio-rs/tokio", LineStatus::Running, "running").time("9s"),
            to_come("read", "Read #8870"),
            to_come("worktree", "Create a worktree at #8870"),
            to_come("agent", "Start Claude"),
        ],
        At::Started | At::Open => vec![
            looked,
            done("clone", "Cloned tokio-rs/tokio", "12s"),
            done("read", "Read #8870", "2s"),
            done("worktree", "Created a worktree at #8870", "4s"),
            done("agent", "Started Claude", "3s"),
        ],
        At::Failed => vec![
            looked,
            CardStep::new("clone", "Couldn't clone tokio-rs/tokio", LineStatus::Failed, "failed")
                .time("9s")
                .reason(REASON),
        ],
        At::Stopped => vec![
            looked,
            CardStep::new(
                "clone",
                "Stopped cloning tokio-rs/tokio",
                LineStatus::Cancelled,
                "stopped",
            )
            .time("9s")
            .reason(LEFT),
        ],
    }
}

fn steps_card(id: &'static str, at: At) -> StepsCard {
    let (title, status, time) = match at {
        At::Starting => ("Starting the session", LineStatus::Running, "10s"),
        At::Started | At::Open => ("Session started", LineStatus::Done, "22s"),
        At::Failed => ("The session didn't start", LineStatus::Failed, "10s"),
        At::Stopped => ("Stopped by you", LineStatus::Cancelled, "10s"),
    };
    let card = steps(at)
        .into_iter()
        .fold(StepsCard::new(id, title, status).time(time), StepsCard::step)
        .open(at != At::Started);
    if at == At::Starting {
        card.action(
            Button::new((gpui_kit::ElementId::from(id), "stop"), "Stop")
                .leading_icon(IconName::Square)
                .accessible_name("Stop starting")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(|_, _, _| {}),
        )
    } else {
        card
    }
}

fn narrow_steps(_: &mut Window, _: &mut App) -> AnyElement {
    StepsCard::new("start", "The session didn't start", LineStatus::Failed)
        .time("1m 4s")
        .step(
            CardStep::new(
                "look",
                "Looked for a clone of containers/podman-desktop-extension-bootc",
                LineStatus::Done,
                "done",
            )
            .time("1s"),
        )
        .step(
            CardStep::new(
                "clone",
                "Couldn't clone containers/podman-desktop-extension-bootc",
                LineStatus::Failed,
                "failed",
            )
            .time("1m 3s")
            .reason(REASON),
        )
        .into_any_element()
}

// The window around it: the pull request's tab, its conversation, its facts.

/// The tab of the pull request, its session's start at `at`.
fn page(at: At, window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("steps-composer", cx, |window, cx| {
        let composer = ComposerState::new("Ask Claude", window, cx);
        if at.over() {
            let input = composer.input().clone();
            input.update(cx, |input, cx| input.set_value(PROMPT, window, cx));
        }
        composer
    });
    let composer = Composer::new("steps-box", &state, "Message to Claude", "Send", "Stop").attach_button(tool(
        "steps-attach",
        IconName::Plus,
        "Attach files",
    ));
    let small = window.viewport_size().width < Width::Reading.rems().to_pixels(window.rem_size()) * 1.5;
    let events = [
        Marker::new("event-review", IconName::Eye, "Your review was requested").time("2h"),
        Marker::new("event-checks", IconName::CircleCheck, "All checks passed").time("1h"),
    ];
    let card = steps_card("start", at);
    let page = Document::new("item", TITLE)
        .head(head(at))
        .margin("Linked", linked(), facts(at));
    let page = if at.over() {
        page.child(
            column()
                .id("start-column")
                .size_full()
                .overflow_y_scroll()
                .py(Space::Lg)
                .gap(Space::Lg)
                .children(events)
                .child(settings(
                    ConversationStart::new("written", "Start a conversation", composer).above(card),
                )),
        )
    } else {
        // The agent's own settings (its model) are known once it runs.
        let composer = if at.started() {
            composer.agent(DropdownMenu::new(
                Button::new("steps-agent", "Claude · Opus")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
                |_, _| Menu::new().item(MenuItem::new("Opus").checked(true)),
            ))
        } else {
            composer.send_blocked("The session is starting")
        };
        page.child(
            column()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                // Scrolled to its end, as a conversation is.
                .justify_end()
                .when(!small, Styled::justify_start)
                .gap(Space::Lg)
                .py(Space::Lg)
                .children(events)
                .child(Message::new("you", Author::You, "You").body(Label::new(PROMPT)))
                .child(card)
                .children(at.started().then(answered)),
        )
        .child(div().pb(Space::Md).child(composer))
    };
    window_of(page, small)
}

/// The settings a session starts with, free to change before trying again.
fn settings(start: ConversationStart) -> ConversationStart {
    let setting = |id: &'static str, name: &'static str, icon, value: &'static str| {
        SessionSetting::new(id, name, icon, value)
            .menu(move |_, _| Menu::new().item(MenuItem::new(value).checked(true)))
    };
    start
        .settings_label("Session settings")
        .setting(setting("steps-start-agent", "Agent", IconName::Bot, "Claude"))
        .setting(setting(
            "steps-start-place",
            "Where it runs",
            IconName::FolderGit2,
            "tokio-rs/tokio",
        ))
        .setting(setting(
            "steps-start-worktree",
            "Worktree",
            IconName::GitBranchPlus,
            "New worktree",
        ))
}

/// What the agent did and said once started.
fn answered() -> Message {
    Message::new("agent", Author::Agent, "Claude")
        .body(Trace::new("work", "Worked for 1m 48s · 11 steps").line(TraceLine::new(
            "work-read",
            "Read harness.rs",
            LineStatus::Done,
        )))
        .body(Markdown::new(
            "answer",
            "I found no other path that leaks.\n\n\
             - `wake_by_val` now releases its reference when the waker panics, which was the missing case.\n\
             - `wake_by_ref` takes no reference of its own, so a panic there leaves none behind.\n\
             - The new test in `task_local_set.rs` covers the first one. A test of `wake_by_ref` would keep it so.\n\n\
             Do you want me to write that second test?",
        ))
}

fn head(at: At) -> DocumentHead {
    let mark = || ItemMark::new(ItemType::PullRequest, ItemState::Open, samples::GITHUB).into_any_element();
    let tabs = TabBar::new("tabs", "Open items")
        .variant(TabVariant::Editor)
        .selected(0)
        .tab(
            Tab::new(REFERENCE)
                .leading(move |_, _| mark())
                .on_close("Close tokio-rs/tokio#8870", |_, _, _| {}),
        );
    let (state, said) = match at {
        At::Starting => (AgentState::Working, "Starting"),
        At::Started | At::Open => (AgentState::Idle, "Idle"),
        At::Failed => (AgentState::Failed, "Didn't start"),
        At::Stopped => (AgentState::Idle, "Stopped"),
    };
    DocumentHead::new("head", tabs)
        .part(SourceMark::new("head-source", samples::GITHUB), "tokio-rs/tokio")
        .part(Icon::new(IconName::GitBranch), "fix-8866 → master")
        .status(AgentStatus::new("session-state", state, said))
}

fn linked() -> Div {
    let item = |id: &'static str, item_type, state, reference: &'static str, title: &'static str| {
        LinkedItem::new(id, ItemMark::new(item_type, state, samples::GITHUB), reference, title).on_click(|_, _, _| {})
    };
    column().child(
        LinkedItems::new("linked", "Linked")
            .action(tool("link-add", IconName::Plus, "Link an item"))
            .item(
                item(
                    "linked-8870",
                    ItemType::PullRequest,
                    ItemState::Open,
                    "tokio#8870",
                    TITLE,
                )
                .selected(true),
            )
            .item(
                item(
                    "linked-8866",
                    ItemType::Issue,
                    ItemState::Open,
                    "tokio#8866",
                    "Waking a LocalSet task by value leaks a reference",
                )
                .relation("fixes"),
            ),
    )
}

fn facts(at: At) -> DescriptionList {
    let facts = DescriptionList::new("facts", "Pull request")
        .vertical(true)
        .item("Status", "Open")
        .item("Repository", "tokio-rs/tokio · github.com")
        .item("Branch", "fix-8866 → master")
        .item("Changes", "4 files, 66 lines added, 9 removed");
    if at.started() {
        facts.item("Session", "Claude, in a new worktree")
    } else {
        facts
    }
}

/// The review requests at the side.
fn inbox() -> SidePanel {
    let rows = [
        (REFERENCE, TITLE, "2h"),
        (
            "acme/widget#42",
            "Add a cache in front of the notifications reader",
            "5h",
        ),
        ("acme/widget#45", "Backport the cache to 1.3", "1d"),
    ];
    SidePanel::new("inbox", "Inbox")
        .header(PanelHeader::new("inbox-header", "Inbox").count(rows.len()))
        .child(
            GroupedList::new("inbox-list", "Inbox").group(rows_of(
                ListGroup::new("inbox-reviews", "Needs you")
                    .count(rows.len())
                    .open(true),
                move || {
                    rows.iter()
                        .enumerate()
                        .map(|(index, (reference, title, time))| {
                            ItemRow::new(("inbox", index), ItemType::PullRequest, ItemState::Open, *title)
                                .source(samples::GITHUB)
                                .reference(*reference)
                                .reason("review requested", Tone::Warning)
                                .time(RelativeTime::new(("inbox-time", index), *time, "30 December 2026"))
                                .selected(index == 0)
                        })
                        .collect()
                },
            )),
        )
}

/// The window around `center`; `small`, without the list at the side.
fn window_of(center: Document, small: bool) -> AnyElement {
    let place = |id: &'static str, icon, label| RailItem::new(id, icon, label).active(id == "inbox-place");
    let window = AppFrame::new("window")
        .title_bar(
            TitleBar::new("window-bar", "Gargouille", super::navigation::window_control_labels())
                .mode(TitleBarMode::ClientSide)
                .end(tool("open-settings", IconName::Settings, "Settings")),
        )
        .rail(
            Rail::new("rail", "Places")
                .item(place("inbox-place", IconName::Inbox, "Inbox"))
                .item(place("agents", IconName::Bot, "Agents"))
                .item(place("views", IconName::LayoutDashboard, "Views")),
        )
        .center(center)
        .status(
            StatusBar::new("status", "Status")
                .start(Label::secondary("Read just now"))
                .end(Label::secondary("0.3.0")),
        );
    if small { window } else { window.left(inbox()) }.into_any_element()
}
