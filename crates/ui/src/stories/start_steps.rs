//! Mockups: a session's start, shown in the chat as the first entry of the turn (#910), in place
//! of the status its composer has today. The user's message is in the chat at once; the steps
//! follow it as they happen; the composer stays free.
//!
//! Three variants, each starting, started (folded, then open), failed and stopped:
//! - **A, a trace:** the first trace of the agent's turn, folded once the agent answers.
//! - **B, a card:** every step from the first moment, those to come too, on a card of its own.
//! - **C, a line:** the step it is on, in one line that opens.
//!
//! Nothing here is wired. Real public data: tokio-rs/tokio#8870; what the agent says is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gargouille_model::{ItemState, ItemType};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, SharedString, Window, div, rems, size};

use super::Story;
use super::fake::{column, rows_of, tool};
use crate::samples;
use crate::tokens::{ControlSize, Space, Tone, Typography, TypographyExt as _};
use crate::{
    AgentState, AgentStatus, AppFrame, Author, Button, ButtonVariant, Card, Collapsible, Composer, ComposerState,
    DescriptionList, Document, DocumentHead, DropdownMenu, GroupedList, IconName, Item, ItemGroup, ItemMark, ItemRow,
    ItemSize, Label, LineStatus, LinkedItem, LinkedItems, ListGroup, Markdown, Marker, Menu, MenuItem, Message,
    PanelHeader, Rail, RailItem, RelativeTime, SidePanel, SourceMark, StatusBar, Tab, TabBar, TabVariant, TitleBar,
    TitleBarMode, Trace, TraceLine,
};

const REFERENCE: &str = "tokio-rs/tokio#8870";
const TITLE: &str = "rt: handle panicking LocalSet waker in wake_by_val";
const PROMPT: &str = "Review the changes. Is there another path where a waker that panics still leaks a reference?";
/// What git says when the network is down, as the app shows it (`git.error.git`).
const REASON: &str = "Git: fatal: unable to access 'https://github.com/tokio-rs/tokio.git/': Could not resolve \
                      host: github.com";
const LEFT: &str = "What was cloned so far was removed.";

pub(super) fn stories() -> Vec<Story> {
    let story = |name, render| Story {
        component: "Mockup",
        name,
        // The user's window: 1707 by 960 px, in rems at the base.
        size: size(rems(1707. / 14.), rems(960. / 14.)),
        render,
    };
    vec![
        story("start-steps-a-starting", |w, cx| page(At::Starting, As::Trace, w, cx)),
        story("start-steps-a-started", |w, cx| page(At::Started, As::Trace, w, cx)),
        story("start-steps-a-open", |w, cx| page(At::Open, As::Trace, w, cx)),
        story("start-steps-a-failed", |w, cx| page(At::Failed, As::Trace, w, cx)),
        story("start-steps-a-stopped", |w, cx| page(At::Stopped, As::Trace, w, cx)),
        story("start-steps-b-starting", |w, cx| page(At::Starting, As::Card, w, cx)),
        story("start-steps-b-started", |w, cx| page(At::Started, As::Card, w, cx)),
        story("start-steps-b-open", |w, cx| page(At::Open, As::Card, w, cx)),
        story("start-steps-b-failed", |w, cx| page(At::Failed, As::Card, w, cx)),
        story("start-steps-b-stopped", |w, cx| page(At::Stopped, As::Card, w, cx)),
        story("start-steps-c-starting", |w, cx| page(At::Starting, As::Line, w, cx)),
        story("start-steps-c-started", |w, cx| page(At::Started, As::Line, w, cx)),
        story("start-steps-c-open", |w, cx| page(At::Open, As::Line, w, cx)),
        story("start-steps-c-failed", |w, cx| page(At::Failed, As::Line, w, cx)),
        story("start-steps-c-stopped", |w, cx| page(At::Stopped, As::Line, w, cx)),
    ]
}

/// The variant that draws the start.
#[derive(Clone, Copy, PartialEq, Eq)]
enum As {
    /// A: the first trace of the agent's turn.
    Trace,
    /// B: a card of its own.
    Card,
    /// C: a line of its own.
    Line,
}

/// Where the start stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// Its repository is being cloned.
    Starting,
    /// The agent answered.
    Started,
    /// The agent answered, the entry opened by the user.
    Open,
    /// The clone failed.
    Failed,
    /// The user stopped it while it cloned.
    Stopped,
}

impl At {
    /// The agent runs.
    fn over(self) -> bool {
        matches!(self, Self::Started | Self::Open)
    }
}

/// One step of the start.
struct Step {
    /// What it does, in the tense of its status: the words say how it went, not the mark alone.
    said: &'static str,
    /// How it went, for assistive technology.
    state: &'static str,
    status: LineStatus,
    took: Option<&'static str>,
}

/// The steps as the app does them: the item's repository looked for among the user's clones,
/// cloned when it is not one of them, the item read for the agent, the worktree made (its branch
/// fetched first), the agent started and its session opened.
fn steps(at: At) -> Vec<Step> {
    let step = |said, state, status, took| Step {
        said,
        state,
        status,
        took,
    };
    let done = |said, took| step(said, "done", LineStatus::Done, Some(took));
    let to_come = |said| step(said, "to do", LineStatus::Pending, None);
    let clone = match at {
        At::Starting => step("Cloning tokio-rs/tokio", "running", LineStatus::Running, Some("9s")),
        At::Failed => step(
            "Couldn't clone tokio-rs/tokio",
            "failed",
            LineStatus::Failed,
            Some("9s"),
        ),
        At::Stopped => step(
            "Stopped cloning tokio-rs/tokio",
            "stopped",
            LineStatus::Cancelled,
            Some("9s"),
        ),
        At::Started | At::Open => done("Cloned tokio-rs/tokio", "12s"),
    };
    let looked = done("Looked for a clone of tokio-rs/tokio", "1s");
    if at.over() {
        vec![
            looked,
            clone,
            done("Read #8870", "2s"),
            done("Created a worktree at #8870", "4s"),
            done("Started Claude", "3s"),
        ]
    } else {
        vec![
            looked,
            clone,
            to_come("Read #8870"),
            to_come("Create a worktree at #8870"),
            to_come("Start Claude"),
        ]
    }
}

/// Stop while it starts, Try again once it failed or was stopped, nothing once started.
fn action(at: At) -> Option<Button> {
    let button = match at {
        At::Starting => Button::new("start-stop", "Stop")
            .leading_icon(IconName::Square)
            .accessible_name("Stop starting"),
        At::Failed | At::Stopped => Button::new("start-again", "Try again").leading_icon(IconName::RefreshCw),
        At::Started | At::Open => return None,
    };
    Some(
        button
            .variant(ButtonVariant::Outline)
            .size(ControlSize::Sm)
            .on_click(|_, _, _| {}),
    )
}

/// Why it did not start, or what stopping left; whole, wrapped.
fn why(at: At) -> Option<Label> {
    match at {
        At::Failed => Some(Label::secondary(REASON).id("start-why")),
        At::Stopped => Some(Label::secondary(LEFT).id("start-why")),
        _ => None,
    }
}

/// A step as a line of a trace, why it failed under it.
fn trace_line(index: usize, step: &Step, at: At) -> TraceLine {
    let line = TraceLine::new(("start-step", index), step.said, step.status);
    let line = match step.took {
        Some(took) => line.description(took),
        None => line,
    };
    match why(at).filter(|_| matches!(step.status, LineStatus::Failed | LineStatus::Cancelled)) {
        Some(why) => line.detail(why).default_open(true),
        None => line,
    }
}

/// A: the first trace of the agent's turn. Its steps show as they happen, as an agent's do.
fn trace(at: At) -> AnyElement {
    let summary = match at {
        At::Starting => "Starting the session · 10s",
        At::Started | At::Open => "Session started in 22s · 5 steps",
        At::Failed => "The session didn't start",
        At::Stopped => "Stopped by you",
    };
    let trace = Trace::new("start", summary)
        .running(at == At::Starting)
        .default_open(at != At::Started);
    let trace = match action(at) {
        Some(action) => trace.trailing(action),
        None => trace,
    };
    steps(at)
        .iter()
        .filter(|step| step.status != LineStatus::Pending)
        .enumerate()
        .fold(trace, |trace, (index, step)| trace.line(trace_line(index, step, at)))
        .into_any_element()
}

/// B: a card of every step, those to come too, its times in a column.
fn card(at: At, cx: &App) -> AnyElement {
    let (title, about) = match at {
        At::Starting => ("Starting the session", "10s"),
        At::Started | At::Open => ("Session started", "22s"),
        At::Failed => ("The session didn't start", "10s"),
        At::Stopped => ("Stopped by you", "10s"),
    };
    let muted = cx.theme().muted_foreground;
    // Once it failed or was stopped, nothing is to come.
    let rows = steps(at)
        .into_iter()
        .filter(|step| at == At::Starting || step.status != LineStatus::Pending)
        .enumerate()
        .map(|(index, step)| {
            let name: SharedString = match step.took {
                Some(took) => format!("{}, {}, {took}", step.said, step.state).into(),
                None => format!("{}, {}", step.said, step.state).into(),
            };
            let mark = step
                .status
                .mark(("start-mark", index), step.said, cx.theme().success, cx);
            let title = Label::new(step.said)
                .typography(Typography::Sm)
                .when(step.status == LineStatus::Pending, |title| title.text_color(muted));
            let row = Item::new(("start-step", index))
                .size(ItemSize::Xs)
                .label(name)
                .media(div().w(Space::Lg).flex().justify_center().child(mark))
                .title_element(title);
            match step.took {
                Some(took) => row.value_element(Label::secondary(took)),
                None => row,
            }
        });
    let content = column()
        // On the header's columns.
        .px(Space::Xs)
        .child(ItemGroup::new("start-steps", "Steps").items(rows))
        .children(why(at).map(|why| {
            // Under the steps' words: their padding and mark, their gap, their outline's border.
            div()
                .ml(Space::Xl)
                .pl(Space::Xs)
                .border_l_1()
                .border_color(gpui_kit::transparent_black())
                .pr(Space::Sm)
                .pb(Space::Xs)
                .child(why)
        }));
    let header = Collapsible::new("start-header", title)
        .columns()
        .description(about)
        .open(at != At::Started)
        .content(content);
    let header = match action(at) {
        Some(action) => header.trailing(action),
        None => header,
    };
    Card::new("start")
        .label(title)
        .p(Space::Xs)
        .child(header)
        .into_any_element()
}

/// C: one line, the step it is on; the steps when it opens.
fn line(at: At) -> AnyElement {
    let (title, about, status) = match at {
        At::Starting => ("Cloning tokio-rs/tokio", "step 2 of 5 · 10s", LineStatus::Running),
        At::Started | At::Open => ("Session started", "22s", LineStatus::Done),
        At::Failed => (
            "The session didn't start: couldn't clone tokio-rs/tokio",
            "10s",
            LineStatus::Failed,
        ),
        At::Stopped => ("Stopped cloning tokio-rs/tokio", "10s", LineStatus::Cancelled),
    };
    let detail = match why(at) {
        Some(why) => why.into_any_element(),
        None => column()
            .children(
                steps(at)
                    .iter()
                    .enumerate()
                    .map(|(index, step)| trace_line(index, step, at)),
            )
            .into_any_element(),
    };
    let line = TraceLine::new("start", title, status)
        .description(about)
        .detail(detail)
        .default_open(!matches!(at, At::Starting | At::Started));
    match action(at) {
        Some(action) => line.trailing(action),
        None => line,
    }
    .into_any_element()
}

// The window around it: the pull request's tab, its conversation, its facts.

/// The tab of the pull request, its session at `at`, the start drawn as `variant`.
fn page(at: At, variant: As, window: &mut Window, cx: &mut App) -> AnyElement {
    let in_turn = variant == As::Trace;
    let start = match variant {
        As::Trace => trace(at),
        As::Card => card(at, cx),
        As::Line => line(at),
    };
    let state = window.use_keyed_state("steps-composer", cx, |window, cx| {
        ComposerState::new("Ask Claude", window, cx)
    });
    let (own, first) = if in_turn {
        (None, Some(start))
    } else {
        (Some(start), None)
    };
    let turn = (in_turn || at.over()).then(|| {
        let message = Message::new("agent", Author::Agent, "Claude");
        let message = match first {
            Some(start) => message.body(start),
            None => message,
        };
        if at.over() { answered(message) } else { message }
    });
    let conversation = column()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .gap(Space::Lg)
        .py(Space::Lg)
        .child(Marker::new("event-review", IconName::Eye, "Your review was requested").time("2h"))
        .child(Marker::new("event-checks", IconName::CircleCheck, "All checks passed").time("1h"))
        .child(Message::new("you", Author::You, "You").body(Label::new(PROMPT)))
        .children(own)
        .children(turn);
    // The agent's own settings (its model) are known once it runs.
    let composer = Composer::new("steps-box", &state, "Message to Claude", "Send", "Stop").attach_button(tool(
        "steps-attach",
        IconName::Plus,
        "Attach files",
    ));
    let composer = if at.over() {
        composer.agent(DropdownMenu::new(
            Button::new("steps-agent", "Claude · Opus")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            |_, _| Menu::new().item(MenuItem::new("Opus").checked(true)),
        ))
    } else {
        composer
    };
    let page = Document::new("item", TITLE)
        .head(head(at))
        .margin("Linked", linked(), facts(at))
        .child(conversation)
        .child(div().pb(Space::Md).child(composer));
    window_of(page)
}

/// What the agent did and said once started.
fn answered(message: Message) -> Message {
    message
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
    if at.over() {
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

fn window_of(center: Document) -> AnyElement {
    let place = |id: &'static str, icon, label| RailItem::new(id, icon, label).active(id == "inbox-place");
    AppFrame::new("window")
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
        .left(inbox())
        .center(center)
        .status(
            StatusBar::new("status", "Status")
                .start(Label::secondary("Read just now"))
                .end(Label::secondary("0.3.0")),
        )
        .into_any_element()
}
