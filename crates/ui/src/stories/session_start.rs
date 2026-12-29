//! Mockups: how a session starts, now that it can run on this computer or in a sandbox (#1185).
//!
//! Three approaches, each with nothing touched, a sandbox chosen with its repository access, and
//! what can't start:
//!
//! - **A, the same row.** The setting saying how the session works in the repository ("New
//!   worktree") offers the sandboxes too. With nothing touched, the row is today's; a sandbox adds
//!   one setting, its access.
//! - **B, a step of its own.** Where it runs is a row of cards under the settings, always in view.
//! - **C, one line that opens.** Every setting is said in one line, which opens a form.
//!
//! A also has its menus, its first time (no template yet), the gateway that doesn't answer, and
//! the session once started. Nothing here is wired; what the catalogue lacks is composed here.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, SharedString, Window, div, rems, size};

use super::Story;
use super::fake::{self, column, tool};
use crate::theme::ActiveSurfaces as _;
use crate::tokens::{ControlSize, Radius, Space, Tone, Typography, TypographyExt as _, Width};
use crate::{
    AgentState, AgentStatus, AppFrame, Author, Button, ButtonVariant, Composer, ComposerState, ConversationStart,
    DescriptionList, Document, DocumentHead, DropdownMenu, FormSection, GroupedList, Hint, IconName, Item, ItemGroup,
    ItemSize, Kbd, Label, LineStatus, LinkedItems, ListGroup, Marker, Menu, MenuItem, Message, PanelHeader, Popover,
    RadioCard, RadioCards, RadioGroup, Rail, RailItem, SessionRow, SessionSetting, SidePanel, StatusBar, Tab, TabBar,
    TabVariant, TitleBar, TitleBarMode, Trace, TraceLine,
};

/// The words the access levels are said in, decided in #1185.
const READ_ONLY: (&str, &str) = ("Read-only", "The agent can clone and fetch. You push from Gargouille.");
const READ_WRITE: (&str, &str) = (
    "Read and write",
    "The agent can also push and open pull requests. It can push to any branch your forge doesn't protect.",
);

const REPOSITORY: &str = "tokio-rs/tokio";
const SANDBOX: &str = "Rust, 8 GB";
const PROMPT: &str =
    "LocalSet aborts the process when a waker panics in wake_by_val. Find out why, and fix it with a test.";

pub(super) fn stories() -> Vec<Story> {
    let story = |name, render| Story {
        component: "Mockup",
        name,
        // The user's window: 1707 by 960 px, in rems at the base.
        size: size(rems(1707. / 14.), rems(960. / 14.)),
        render,
    };
    vec![
        story("session-start-a-default", |w, cx| row(Row::Default, w, cx)),
        story("session-start-a-first-time", |w, cx| row(Row::FirstTime, w, cx)),
        story("session-start-a-where", |w, cx| row(Row::Where, w, cx)),
        story("session-start-a-sandbox", |w, cx| row(Row::Sandbox, w, cx)),
        story("session-start-a-access", |w, cx| row(Row::Access, w, cx)),
        story("session-start-a-problem", |w, cx| row(Row::SignIn, w, cx)),
        story("session-start-a-agents", |w, cx| row(Row::Agents, w, cx)),
        story("session-start-a-gateway", |w, cx| row(Row::Gateway, w, cx)),
        story("session-start-a-gateway-menu", |w, cx| row(Row::GatewayMenu, w, cx)),
        story("session-start-a-started", started),
        story("session-start-b-default", |w, cx| step(Step::Default, w, cx)),
        story("session-start-b-sandbox", |w, cx| step(Step::Sandbox, w, cx)),
        story("session-start-b-problem", |w, cx| step(Step::SignIn, w, cx)),
        story("session-start-c-default", |w, cx| line(Line::Default, w, cx)),
        story("session-start-c-sandbox", |w, cx| line(Line::Sandbox, w, cx)),
        story("session-start-c-problem", |w, cx| line(Line::SignIn, w, cx)),
    ]
}

// What every variant shares: the window as the app has it, the composer.

/// The window as the app draws it today: the palette's field and the settings in the title bar,
/// three places, the sessions, `center`, the status bar.
fn window_of(center: Document, started: bool, cx: &App) -> AnyElement {
    let place = |id: &'static str, icon, label| RailItem::new(id, icon, label).active(id == "agents");
    AppFrame::new("window")
        .title_bar(
            TitleBar::new("window-bar", "Gargouille", super::navigation::window_control_labels())
                .mode(TitleBarMode::ClientSide)
                .center(palette_field(cx))
                .end(tool("open-settings", IconName::Settings, "Settings")),
        )
        .rail(
            Rail::new("rail", "Places")
                .item(place("inbox", IconName::Inbox, "Inbox"))
                .item(place("agents", IconName::Bot, "Agents"))
                .item(place("views", IconName::LayoutDashboard, "Views")),
        )
        .left(sessions(started))
        .center(center)
        .status(
            StatusBar::new("status", "Status")
                .start(Label::secondary("Read just now"))
                .end(Label::secondary("0.3.0")),
        )
        .into_any_element()
}

/// The command palette's field at rest: a picture of it, the palette has its own stories.
fn palette_field(cx: &App) -> Div {
    div()
        .w(Width::Sheet)
        .h(ControlSize::Sm.height())
        .px(Space::Sm)
        .flex()
        .items_center()
        .gap(Space::Sm)
        .rounded(Radius::Md.get(cx))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.surfaces().island)
        .child(Icon::new(IconName::Search).size(Space::Lg))
        .child(
            div()
                .flex_1()
                .child(Label::secondary("Type a command or an item, or paste a link")),
        )
        .children(
            gpui_kit::Keystroke::parse("ctrl-k")
                .ok()
                .map(|keys| Kbd::new("palette-key", keys)),
        )
}

/// The sessions at the side; the one just started first, once it is.
fn sessions(started: bool) -> SidePanel {
    let session = |id: &'static str, title: &'static str, state, label: &'static str, about: &'static str| {
        SessionRow::new(id, title, state, label).last(about)
    };
    let count = if started { 3 } else { 2 };
    SidePanel::new("agents", "Agents")
        .header(
            PanelHeader::new("agents-header", "Agents")
                .count(count)
                .show_actions(true)
                .action(tool("new-session", IconName::Plus, "New session")),
        )
        .child(
            GroupedList::new("sessions", "Agents")
                .group(fake::rows_of(
                    ListGroup::new("s-progress", "In progress").count(count).open(true),
                    move || {
                        let new = started.then(|| {
                            session(
                                "s-localset",
                                "Fix the LocalSet abort",
                                AgentState::Idle,
                                "Idle",
                                "Claude · tokio-rs/tokio",
                            )
                            .selected(true)
                        });
                        new.into_iter()
                            .chain([
                                session(
                                    "s-glob",
                                    "Speed up glob matching",
                                    AgentState::Working,
                                    "Working",
                                    "OpenCode · BurntSushi/ripgrep",
                                ),
                                session(
                                    "s-hints",
                                    "Clearer lifetime hints",
                                    AgentState::NeedsYou,
                                    "Needs you",
                                    "Claude · dtolnay/syn",
                                ),
                            ])
                            .collect()
                    },
                ))
                .group(ListGroup::new("s-done", "Done").count(4)),
        )
}

/// The head of the session's tab: its name, then `parts`, as the app says them.
fn head(title: &'static str, parts: &[(IconName, &'static str)]) -> DocumentHead {
    let tabs = TabBar::new("tabs", "Open tabs")
        .variant(TabVariant::Editor)
        .selected(0)
        .tab(
            Tab::new(title)
                .icon(IconName::Bot)
                .on_close(format!("Close {title}"), |_, _, _| {}),
        );
    parts
        .iter()
        .fold(DocumentHead::new("head", tabs), |head, (icon, text)| {
            head.part(*icon, *text)
        })
}

/// The composer of a session not started yet, `written` in it; `blocked`: why it can't go.
fn composer(
    agent: &'static str,
    written: Option<&'static str>,
    blocked: Option<&'static str>,
    window: &mut Window,
    cx: &mut App,
) -> Composer {
    let state = window.use_keyed_state("start-composer", cx, |window, cx| {
        let composer = ComposerState::new(format!("Ask {agent}"), window, cx);
        if let Some(text) = written {
            let input = composer.input().clone();
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        composer
    });
    let composer = Composer::new("start-box", &state, format!("Message to {agent}"), "Send", "Stop")
        .attach_button(tool("start-attach", IconName::Plus, "Attach files"));
    match blocked {
        Some(why) => composer.send_blocked(why),
        None => composer,
    }
}

/// The tab of a session not started yet: `start` in the middle of its reading column.
fn draft(parts: &[(IconName, &'static str)], start: ConversationStart, cx: &App) -> AnyElement {
    let page = Document::new("draft", "New session")
        .head(head("New session", parts))
        .child(start);
    window_of(page, false, cx)
}

fn start(composer: Composer) -> ConversationStart {
    ConversationStart::new("start", "Start a session", composer).settings_label("Session settings")
}

/// Why it can't start and what fixes it, in sight under the settings.
fn problem(text: &'static str, action: &'static str) -> Hint {
    Hint::new("start-problem", text)
        .icon(IconName::TriangleAlert)
        .tone(Tone::Warning)
        .on_action(action, |_, _, _| {})
        .w_full()
        .px(Space::Sm)
}

const SIGN_IN: &str = "Claude uses your own sign-in, which stays on this computer. In a sandbox it needs an LLM \
                       provider.";
const SIGN_IN_FIX: &str = "Choose a provider…";
const GATEWAY: &str = "The sandbox gateway at 127.0.0.1:8080 doesn't answer, so Rust, 8 GB can't start.";
const GATEWAY_FIX: &str = "Try again";

// The menus: the agents, how it works in the repository and where, the access.

/// The agents; in a sandbox, those that can't run there and why, in their name too (#706).
fn agent_menu(sandbox: bool) -> Menu {
    let menu = Menu::new()
        .item(MenuItem::new("Claude").checked(true))
        .item(MenuItem::new("OpenCode").checked(false));
    let menu = if sandbox {
        menu.item(
            MenuItem::new("Codex (not in this sandbox)")
                .description("Rust, 8 GB holds Claude, Gemini CLI and OpenCode")
                .checked(false)
                .disabled(true),
        )
        .item(
            MenuItem::new("Gemini CLI (needs an LLM provider)")
                .description("Its own sign-in stays on this computer")
                .checked(false)
                .disabled(true),
        )
    } else {
        menu.item(MenuItem::new("Codex").checked(false))
            .item(MenuItem::new("Gemini CLI").checked(false))
    };
    menu.separator()
        .item(MenuItem::new("Agent settings…").icon(IconName::Settings2))
}

/// What the user has set up of sandboxes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sandboxes {
    /// No template.
    None,
    /// Two templates.
    Ready,
    /// Two templates, their gateway not answering.
    Unreachable,
}

/// How the session works in its repository, on this computer; or the sandbox it runs in.
fn where_menu(sandboxes: Sandboxes, in_sandbox: bool) -> Menu {
    let menu = if sandboxes == Sandboxes::None {
        Menu::new()
    } else {
        Menu::new().header("This computer")
    };
    let menu = menu
        .item(
            MenuItem::new("New worktree")
                .description("A copy of its own on a new branch, your clone untouched")
                .icon(IconName::GitBranchPlus)
                .checked(!in_sandbox),
        )
        .item(
            MenuItem::new("Local")
                .description("In your clone, its branch and files as they are")
                .icon(IconName::GitBranch)
                .checked(false),
        )
        .separator();
    if sandboxes == Sandboxes::None {
        return menu.item(MenuItem::new("Set up a sandbox…").icon(IconName::Box));
    }
    let off = sandboxes == Sandboxes::Unreachable;
    let template = |name: &'static str, holds: &'static str, checked| {
        let (name, about) = if off {
            (
                format!("{name} (gateway not reached)"),
                "It can't start until the gateway answers",
            )
        } else {
            (name.to_owned(), holds)
        };
        MenuItem::new(name)
            .description(about)
            .icon(IconName::Box)
            .checked(checked)
            .disabled(off)
    };
    menu.header("Sandbox")
        .item(template(
            SANDBOX,
            "A fresh clone, with Claude, Gemini CLI and OpenCode",
            in_sandbox,
        ))
        .item(template("Web", "A fresh clone, with Claude and Codex", false))
        .separator()
        .item(MenuItem::new("Sandbox settings…").icon(IconName::Settings2))
}

fn access_menu(write: bool) -> Menu {
    let level = |(name, about): (&'static str, &'static str), icon, checked| {
        MenuItem::new(name).description(about).icon(icon).checked(checked)
    };
    Menu::new()
        .item(level(READ_ONLY, IconName::Lock, !write))
        .item(level(READ_WRITE, IconName::LockOpen, write))
}

fn agent_setting(sandbox: bool) -> SessionSetting {
    SessionSetting::new("start-agent", "Agent", IconName::Bot, "Claude").menu(move |_, _| agent_menu(sandbox))
}

fn repository_setting() -> SessionSetting {
    SessionSetting::new("start-repository", "Repository", IconName::FolderGit2, REPOSITORY)
}

// A: the same row.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    /// Nothing touched: today's row.
    Default,
    /// No template yet, the menu open.
    FirstTime,
    /// Templates, the menu open.
    Where,
    /// A sandbox chosen.
    Sandbox,
    /// Its access menu open.
    Access,
    /// Claude signed in on its own.
    SignIn,
    /// The agents, open in a sandbox.
    Agents,
    /// A sandbox chosen (the user's default), its gateway not answering.
    Gateway,
    /// The gateway not answering, the menu open.
    GatewayMenu,
}

const ON_THIS_COMPUTER: [(IconName, &str); 3] = [
    (IconName::Bot, "Claude"),
    (IconName::FolderGit2, REPOSITORY),
    (IconName::GitBranchPlus, "New worktree"),
];
const IN_SANDBOX: [(IconName, &str); 4] = [
    (IconName::Bot, "Claude"),
    (IconName::FolderGit2, REPOSITORY),
    (IconName::Box, SANDBOX),
    (IconName::Lock, READ_ONLY.0),
];

fn row(state: Row, window: &mut Window, cx: &mut App) -> AnyElement {
    let sandbox = matches!(
        state,
        Row::Sandbox | Row::Access | Row::SignIn | Row::Agents | Row::Gateway
    );
    let sandboxes = match state {
        Row::FirstTime => Sandboxes::None,
        Row::Gateway | Row::GatewayMenu => Sandboxes::Unreachable,
        _ => Sandboxes::Ready,
    };
    let problem_said = match state {
        Row::SignIn => Some((SIGN_IN, SIGN_IN_FIX)),
        Row::Gateway => Some((GATEWAY, GATEWAY_FIX)),
        _ => None,
    };
    let blocked = problem_said.map(|(why, _)| why);
    let written = (sandbox || state == Row::GatewayMenu).then_some(PROMPT);
    let (icon, value) = if sandbox {
        (IconName::Box, SANDBOX)
    } else {
        (IconName::GitBranchPlus, "New worktree")
    };
    let start = start(composer("Claude", written, blocked, window, cx))
        .setting(agent_setting(sandbox))
        .setting(repository_setting())
        .setting(
            SessionSetting::new("start-where", "Where it runs", icon, value)
                .menu(move |_, _| where_menu(sandboxes, sandbox)),
        );
    let start = if sandbox {
        start.setting(
            SessionSetting::new("start-access", "Repository access", IconName::Lock, READ_ONLY.0)
                .menu(|_, _| access_menu(false)),
        )
    } else {
        start
    };
    let start = match problem_said {
        Some((why, fix)) => start.suggestion(problem(why, fix)),
        None => start,
    };
    let parts: &[_] = if sandbox { &IN_SANDBOX } else { &ON_THIS_COMPUTER };
    draft(parts, start, cx)
}

/// The session once started, in a sandbox: where it runs and its access in its head, whole in
/// its details.
fn started(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("started-composer", cx, |window, cx| {
        ComposerState::new("Ask Claude", window, cx)
    });
    let actions = div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .child(
            Button::new("show-conversation", "Conversation")
                .leading_icon(IconName::MessageCircle)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .selected(true),
        )
        .child(
            Button::new("show-changes", "Changes")
                .leading_icon(IconName::FileDiff)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .child(tool("session-push", IconName::ArrowUp, "Push"))
        .child(tool("session-rename", IconName::FilePen, "Rename"))
        .child(tool("session-done", IconName::Check, "Mark as done"))
        .child(tool("session-close", IconName::CircleX, "Close the session"))
        .child(tool("session-delete", IconName::Trash, "Delete the session"));
    let head = head(
        "Fix the LocalSet abort",
        &[
            (IconName::Bot, "Claude"),
            (IconName::FolderGit2, REPOSITORY),
            (IconName::GitBranch, "gargouille/localset-abort"),
            (IconName::Box, SANDBOX),
            (IconName::Lock, READ_ONLY.0),
        ],
    )
    .status(AgentStatus::new("session-state", AgentState::Idle, "Idle"))
    .trailing(actions);
    let conversation = column()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .gap(Space::Lg)
        .py(Space::Lg)
        .child(Message::new("you", Author::You, "You").body(Label::new(PROMPT)))
        .child(Marker::new(
            "sandbox-ready",
            IconName::Box,
            "Sandbox ready · tokio-rs/tokio cloned at master",
        ))
        .child(
            Message::new("agent", Author::Agent, "Claude").body(
                column()
                    .gap(Space::Md)
                    .child(Trace::new("trace", "Worked for 4m 12s · 17 steps").line(TraceLine::new(
                        "trace-line",
                        "Ran the tests",
                        LineStatus::Done,
                    )))
                    .child(Label::new(
                        "The panic unwound out of the waker's drop, which aborts. The reference is now released \
                         before the panic goes on, and a new test in task_local_set.rs covers it. The fix is \
                         committed: push it when you have read it.",
                    )),
            ),
        );
    let details = DescriptionList::new("session-details", "Session")
        .vertical(true)
        .item("Runs in", "Rust, 8 GB, a sandbox")
        .item("Repository access", "Read-only: you push from Gargouille")
        .item("Repository", "tokio-rs/tokio · github.com")
        .item("Branch", "gargouille/localset-abort")
        .item("Status", "Open")
        .item("Snapshots", "3");
    let page = Document::new("session", "Fix the LocalSet abort")
        .head(head)
        .margin(
            "Session",
            column()
                .child(LinkedItems::new("linked", "Linked").action(tool("link-add", IconName::Plus, "Link an item")))
                .child(Label::secondary("Nothing linked yet").px(Space::Sm)),
            details,
        )
        .child(conversation)
        .child(
            div().pb(Space::Md).child(
                Composer::new("session-box", &state, "Message to Claude", "Send", "Stop")
                    .attach_button(tool("session-attach", IconName::Plus, "Attach files"))
                    .agent(DropdownMenu::new(
                        Button::new("session-agent", "Claude · Opus")
                            .variant(ButtonVariant::Ghost)
                            .size(ControlSize::Sm),
                        |_, _| Menu::new().item(MenuItem::new("Opus").checked(true)),
                    )),
            ),
        );
    window_of(page, true, cx)
}

// B: a step of its own.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Default,
    Sandbox,
    SignIn,
}

/// A card's name, its icon before it: the picture a choice card has room for.
fn card(icon: IconName, name: &'static str, about: &'static str) -> RadioCard {
    RadioCard::new(name)
        .preview(Icon::new(icon).size(Space::Lg))
        .description(about)
}

/// The access levels, both in sight with what they mean.
fn access_group() -> RadioGroup {
    RadioGroup::new("access", "Repository access")
        .size(ControlSize::Sm)
        .option_with_description(READ_ONLY.0, READ_ONLY.1)
        .option_with_description(READ_WRITE.0, READ_WRITE.1)
        .selected(Some(0))
        .on_change(|_, _, _| {})
}

fn step(state: Step, window: &mut Window, cx: &mut App) -> AnyElement {
    let sandbox = state != Step::Default;
    let blocked = (state == Step::SignIn).then_some(SIGN_IN);
    let start = start(composer("Claude", sandbox.then_some(PROMPT), blocked, window, cx))
        .setting(agent_setting(sandbox))
        .setting(repository_setting());
    let start = if sandbox {
        start
    } else {
        start.setting(
            SessionSetting::new("start-worktree", "Worktree", IconName::GitBranchPlus, "New worktree")
                .menu(|_, _| Menu::new()),
        )
    };
    let places = RadioCards::new("places", "Where it runs")
        .card(card(
            IconName::Monitor,
            "This computer",
            "With your tools and your access",
        ))
        .card(card(IconName::Box, SANDBOX, "Sandbox with 3 agents"))
        .card(card(IconName::Box, "Web", "Sandbox with 2 agents"))
        .selected(Some(usize::from(sandbox)))
        .on_change(|_, _, _| {});
    let panel = column()
        .w_full()
        .pt(Space::Md)
        .gap(Space::Lg)
        .child(
            FormSection::new("where", "Where it runs").child(
                column()
                    .gap(Space::Sm)
                    .child(places)
                    .children((state == Step::SignIn).then(|| problem(SIGN_IN, SIGN_IN_FIX))),
            ),
        )
        .children(sandbox.then(|| FormSection::new("access-section", "Repository access").child(access_group())));
    let parts: &[_] = if sandbox { &IN_SANDBOX } else { &ON_THIS_COMPUTER };
    draft(parts, start.suggestion(panel), cx)
}

// C: one line that opens.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    Default,
    Sandbox,
    SignIn,
}

/// A row of the form: what it sets, its value at the end, a menu of the others.
fn form_row(
    id: &'static str,
    name: &'static str,
    value: &'static str,
    menu: impl Fn(&mut Window, &mut App) -> Menu + 'static,
) -> Item {
    Item::new(id).size(ItemSize::Xs).title(name).action(DropdownMenu::new(
        Button::new(SharedString::from(format!("{id}-value")), value)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .accessible_name(format!("{name}: {value}")),
        menu,
    ))
}

/// The form the line opens: every setting on a row, what needs words in full.
fn form(state: Line) -> AnyElement {
    let agent = form_row("form-agent", "Agent", "Claude", |_, _| agent_menu(true));
    let agent = if state == Line::SignIn {
        agent.description_element(
            Hint::new("form-problem", SIGN_IN)
                .icon(IconName::TriangleAlert)
                .tone(Tone::Warning)
                .on_action(SIGN_IN_FIX, |_, _, _| {}),
        )
    } else {
        agent
    };
    column()
        .w(Width::Dialog)
        .gap(Space::Sm)
        .child(
            ItemGroup::new("form", "Session settings")
                .item(agent)
                .item(form_row("form-repository", "Repository", REPOSITORY, |_, _| {
                    Menu::new()
                }))
                .item(form_row("form-where", "Where it runs", SANDBOX, |_, _| {
                    where_menu(Sandboxes::Ready, true)
                })),
        )
        .child(
            column()
                .pl(Space::Xs)
                // The radio group lets its descriptions run past its end by a radio's width.
                .pr(Space::Xl)
                .gap(Space::Sm)
                .child(
                    Label::new("Repository access")
                        .typography(Typography::Sm)
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(access_group()),
        )
        .into_any_element()
}

fn line(state: Line, window: &mut Window, cx: &mut App) -> AnyElement {
    let sandbox = state != Line::Default;
    let blocked = (state == Line::SignIn).then_some(SIGN_IN);
    let (icon, said, parts): (_, _, &[_]) = if sandbox {
        (
            IconName::Box,
            "Claude on tokio-rs/tokio, in Rust, 8 GB, read-only",
            &IN_SANDBOX,
        )
    } else {
        (
            IconName::Monitor,
            "Claude on tokio-rs/tokio, in a new worktree on this computer",
            &ON_THIS_COMPUTER,
        )
    };
    let summary = Button::new("summary", said)
        .leading_icon(icon)
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .accessible_name(format!("Session settings: {said}"));
    let summary = Popover::new("summary-form", summary, move |_, _| form(state))
        .caret()
        .label("Session settings")
        .default_open(sandbox);
    let start = start(composer("Claude", sandbox.then_some(PROMPT), blocked, window, cx)).suggestion(summary);
    draft(parts, start, cx)
}
