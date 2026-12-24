//! Stories of Gargouille's own components.

#![expect(
    clippy::disallowed_methods,
    reason = "a story's canvas is a fixed size, not part of the interface"
)]

use gargouille_model::agent::{
    ChoiceOption, Command, ConfigCategory, ConfigChoice, ConfigChoices, ConfigGroup, ConfigKind, ConfigOption,
    Field as QuestionField, FieldKind, Location, PermissionKind, PlanStatus, Question, RequestId, TextFormat, ToolCall,
    ToolContent, ToolKind, ToolStatus,
};
use gargouille_model::{ItemState, ItemType};
use gpui_kit::base::input::Position;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, Hsla, SharedString, Window, div, rems, size};

use super::Story;
use crate::samples;
use crate::tokens::{ControlSize, Space, Tone, Width};
use crate::{
    AgentState, AgentStatus, AttachmentChip, Author, Brief, Button, ButtonVariant, Card, CheckRow, CheckState,
    ChecksStatus, ChoiceCard, Comment, Composer, ComposerState, ComposerStatus, ConfigMenu, ConfigPicker, Confirmation,
    ContextChip, ContextUsage, Conversation, DropdownMenu, IconName, InputState, ItemCard, ItemChip, ItemIcon,
    ItemMark, ItemRow, Label, LabelTag, LineStatus, LinkedItem, Markdown, Marker, Menu, MenuItem, Message,
    MessageScrollerState, Plan, QuestionForm, QuestionFormState, QuestionLabels, Questionnaire, RelativeTime, Segment,
    SessionRow, SourceMark, StateTag, TimelineEvent, Trace, TraceLine,
};

pub(super) fn stories() -> Vec<Story> {
    let mut stories = item_stories();
    stories.extend(discussion_stories());
    stories.extend(agent_stories());
    stories.extend(turn_stories());
    stories.extend(composer_stories());
    stories.extend(background_stories());
    stories.extend(composer_sending_stories());
    stories
}

/// The items and their facts.
fn item_stories() -> Vec<Story> {
    vec![
        Story {
            component: "ItemChip",
            name: "item-chips",
            size: size(rems(36.), rems(5.)),
            render: item_chips,
        },
        Story {
            component: "ItemChip",
            name: "item-chip-links",
            size: size(rems(44.), rems(22.)),
            render: item_chip_links,
        },
        Story {
            component: "ItemCard",
            name: "item-cards",
            size: size(rems(26.), rems(17.)),
            render: item_cards,
        },
        Story {
            component: "ItemIcon",
            name: "item-icons",
            size: size(rems(22.), rems(2.5)),
            render: item_icons,
        },
        Story {
            component: "StateTag",
            name: "state-tags",
            size: size(rems(30.), rems(2.5)),
            render: state_tags,
        },
        Story {
            component: "LabelTag",
            name: "label-tags",
            size: size(rems(30.), rems(2.5)),
            render: label_tags,
        },
        // A label longer than its line, in a narrow column: cut inside it.
        Story {
            component: "LabelTag",
            name: "label-tags-narrow",
            size: size(rems(20.), rems(6.)),
            render: label_tags_narrow,
        },
        Story {
            component: "RelativeTime",
            name: "relative-time",
            size: size(rems(12.), rems(2.5)),
            render: relative_time,
        },
        Story {
            component: "ItemRow",
            name: "item-rows",
            size: size(rems(32.), rems(15.)),
            render: item_rows,
        },
        Story {
            component: "ItemRow",
            name: "item-rows-pending",
            size: size(rems(32.), rems(7.5)),
            render: item_rows_pending,
        },
        Story {
            component: "ItemRow",
            name: "item-rows-brief-failed",
            size: size(rems(32.), rems(7.5)),
            render: item_rows_brief_failed,
        },
        Story {
            component: "CheckRow",
            name: "check-rows",
            size: size(rems(30.), rems(12.)),
            render: check_rows,
        },
    ]
}

/// What is said and what happened on an item.
fn discussion_stories() -> Vec<Story> {
    vec![
        Story {
            component: "Comment",
            name: "comment",
            size: size(rems(36.), rems(7.)),
            render: comment,
        },
        Story {
            component: "Comment",
            name: "comment-folded",
            size: size(rems(40.), rems(11.)),
            render: comment_folded,
        },
        Story {
            component: "Comment",
            name: "comment-long-author",
            size: size(rems(24.), rems(9.)),
            render: comment_long_author,
        },
        Story {
            component: "Comment",
            name: "comment-highlighted",
            size: size(rems(31.), rems(69.)),
            render: comment_highlighted,
        },
        Story {
            component: "TimelineEvent",
            name: "timeline-events",
            size: size(rems(36.), rems(6.)),
            render: timeline_events,
        },
    ]
}

/// Sources, the agent and the conversation.
#[expect(clippy::too_many_lines, reason = "one entry per story, read top to bottom")]
fn agent_stories() -> Vec<Story> {
    vec![
        Story {
            component: "SourceMark",
            name: "source-marks",
            size: size(rems(20.), rems(3.5)),
            render: source_marks,
        },
        Story {
            component: "SessionRow",
            name: "session-rows",
            size: size(rems(32.), rems(17.)),
            render: session_rows,
        },
        Story {
            component: "AgentStatus",
            name: "agent-statuses",
            size: size(rems(30.), rems(2.5)),
            render: agent_statuses,
        },
        Story {
            component: "Brief",
            name: "brief",
            size: size(rems(36.), rems(15.5)),
            render: brief,
        },
        Story {
            component: "Brief",
            name: "brief-what-was-wrong",
            size: size(rems(36.), rems(26.)),
            render: brief_what_was_wrong,
        },
        Story {
            component: "BriefOff",
            name: "brief-off",
            size: size(rems(36.), rems(6.5)),
            render: brief_off,
        },
        Story {
            component: "Hint",
            name: "inbox-rules-only-hint",
            size: size(rems(26.), rems(22.)),
            render: inbox_rules_only_hint,
        },
        Story {
            component: "PendingBrief",
            name: "brief-pending",
            size: size(rems(36.), rems(7.)),
            render: brief_pending,
        },
        Story {
            component: "BriefFailed",
            name: "brief-failed",
            size: size(rems(36.), rems(5.)),
            render: brief_failed,
        },
        Story {
            component: "Message",
            name: "messages",
            size: size(rems(40.), rems(16.)),
            render: messages,
        },
        Story {
            component: "AttachmentChip",
            name: "attachment-chips",
            size: size(rems(48.), rems(9.)),
            render: attachment_chips,
        },
        Story {
            component: "ContextChip",
            name: "context-chips",
            size: size(rems(30.), rems(2.5)),
            render: context_chips,
        },
        Story {
            component: "ItemMark",
            name: "item-marks",
            size: size(rems(16.), rems(2.5)),
            render: item_marks,
        },
        Story {
            component: "LinkedItem",
            name: "linked-items",
            size: size(rems(32.), rems(8.)),
            render: linked_items,
        },
        Story {
            component: "LinkedItem",
            name: "linked-items-hover",
            size: size(rems(52.), rems(6.)),
            render: linked_items_hover,
        },
        Story {
            component: "LinkedItem",
            name: "linked-items-long",
            size: size(rems(22.), rems(6.)),
            render: linked_items_long,
        },
        // The keyboard on the cut row (its ring): what it says whole over it, covering the row
        // before it, none after. The list at the right, as in a session's margin: the tooltip
        // opens towards the window.
        Story {
            component: "LinkedItem",
            name: "linked-items-long-tip",
            size: size(rems(64.), rems(9.)),
            render: linked_items_long_tip,
        },
        Story {
            component: "Trace",
            name: "trace",
            size: size(rems(40.), rems(24.)),
            render: trace,
        },
        Story {
            component: "ImageThumbnail",
            name: "trace-images",
            size: size(rems(40.), rems(18.)),
            render: trace_images,
        },
        Story {
            component: "Trace",
            name: "trace-long-commands",
            size: size(rems(40.), rems(12.)),
            render: trace_long_commands,
        },
        Story {
            component: "Marker",
            name: "markers",
            size: size(rems(36.), rems(13.)),
            render: markers,
        },
        Story {
            component: "Questionnaire",
            name: "questionnaire",
            size: size(rems(36.), rems(27.)),
            render: questionnaire,
        },
        Story {
            component: "Card",
            name: "card",
            size: size(rems(24.), rems(8.5)),
            render: card,
        },
    ]
}

fn item_icons(_: &mut Window, _: &mut App) -> AnyElement {
    let icons = [
        (ItemType::PullRequest, ItemState::Open),
        (ItemType::PullRequest, ItemState::Draft),
        (ItemType::PullRequest, ItemState::Merged),
        (ItemType::PullRequest, ItemState::Closed),
        (ItemType::Issue, ItemState::Open),
        (ItemType::Issue, ItemState::Done),
        (ItemType::Issue, ItemState::Closed),
        (ItemType::Issue, ItemState::Unknown),
        (ItemType::Ticket, ItemState::Open),
        (ItemType::Ticket, ItemState::Done),
        (ItemType::Ticket, ItemState::Closed),
    ];
    div()
        .flex()
        .gap(Space::Md)
        .children(icons.map(|(item_type, state)| ItemIcon::new(item_type, state)))
        .into_any_element()
}

fn state_tags(_: &mut Window, _: &mut App) -> AnyElement {
    // A change closed unmerged is red, an issue closed without being done is grey.
    let states = [
        (ItemType::PullRequest, ItemState::Open, "Open"),
        (ItemType::PullRequest, ItemState::Draft, "Draft"),
        (ItemType::PullRequest, ItemState::Merged, "Merged"),
        (ItemType::PullRequest, ItemState::Closed, "Closed"),
        (ItemType::Issue, ItemState::Done, "Done"),
        (ItemType::Issue, ItemState::Closed, "Not planned"),
    ];
    div()
        .flex()
        .gap(Space::Sm)
        .children(states.map(|(item_type, state, label)| StateTag::new(label, item_type, state, label)))
        .into_any_element()
}

/// A label colour, as a forge sends it (a value of the data, not of the theme).
fn forge_color(hue: f32) -> Hsla {
    Hsla {
        h: hue,
        s: 0.65,
        l: 0.5,
        a: 1.,
    }
}

fn label_tags(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .gap(Space::Xs)
        .child(LabelTag::new("bug", "bug", forge_color(0.0)))
        .child(LabelTag::new("enhancement", "enhancement", forge_color(0.55)))
        .child(LabelTag::new("docs", "documentation", forge_color(0.33)))
        .into_any_element()
}

/// Labels in a column the side panel's narrowest wide, wrapping as an item's labels do: a label
/// longer than the line is cut with an ellipsis inside it, its dot whole; the others stay whole.
fn label_tags_narrow(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::Sidebar)
        .flex()
        .flex_wrap()
        .gap(Space::Xs)
        .child(LabelTag::new(
            "long",
            "kind/a-very-long-label-name-without-any-space-in-it-at-all",
            forge_color(0.08),
        ))
        .child(LabelTag::new("bug", "kind/bug", forge_color(0.0)))
        .child(LabelTag::new("first", "good first issue", forge_color(0.55)))
        .into_any_element()
}

fn relative_time(_: &mut Window, _: &mut App) -> AnyElement {
    RelativeTime::new("updated", "2h", "2 December 2026, 14:03").into_any_element()
}

fn row_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new()
        .item(MenuItem::new("Open"))
        .item(MenuItem::new("Mark as done"))
}

/// Rows whose brief is being written: with a reference and a time, and with a brief already.
fn item_rows_pending(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::ListPane)
        .flex()
        .flex_col()
        .child(
            ItemRow::new(
                "pending-1",
                ItemType::PullRequest,
                ItemState::Open,
                "Add a cache in front of the notifications reader",
            )
            .source(samples::GITHUB)
            .reference("acme/widget#42")
            .meta("review requested")
            .time(RelativeTime::new("pending-1-time", "2h", "2 December 2026, 14:03"))
            .pending("Writing the brief")
            .unread(true),
        )
        .child(
            ItemRow::new(
                "pending-2",
                ItemType::Ticket,
                ItemState::Open,
                "Release new version of the extension",
            )
            .source(samples::JIRA)
            .brief("Waiting on the 1.3 pipeline; nothing for you yet")
            .reference("KEY-1288")
            .time(RelativeTime::new("pending-2-time", "1d", "1 December 2026, 09:45"))
            .pending("Writing the brief"),
        )
        .into_any_element()
}

/// Rows whose brief could not be written: the quiet marker where the spinner was, with or
/// without an earlier brief.
fn item_rows_brief_failed(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::ListPane)
        .flex()
        .flex_col()
        .child(
            ItemRow::new(
                "failed-1",
                ItemType::PullRequest,
                ItemState::Open,
                "Add a cache in front of the notifications reader",
            )
            .source(samples::GITHUB)
            .reference("acme/widget#42")
            .meta("review requested")
            .time(RelativeTime::new("failed-1-time", "2h", "2 December 2026, 14:03"))
            .failed("The brief failed")
            .unread(true),
        )
        .child(
            ItemRow::new(
                "failed-2",
                ItemType::Ticket,
                ItemState::Open,
                "Release new version of the extension",
            )
            .source(samples::JIRA)
            .brief("Waiting on the 1.3 pipeline; nothing for you yet")
            .reference("KEY-1288")
            .time(RelativeTime::new("failed-2-time", "1d", "1 December 2026, 09:45"))
            .failed("The brief failed"),
        )
        .into_any_element()
}

fn item_rows(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::ListPane)
        .flex()
        .flex_col()
        .child(
            ItemRow::new(
                "row-1",
                ItemType::PullRequest,
                ItemState::Open,
                "Add a cache in front of the notifications reader",
            )
            .source(samples::GITHUB)
            .brief("Your approval was reset by a new commit")
            .reference("acme/widget#42")
            .author("Ada Lovelace", None)
            .reason("re-review", Tone::Warning)
            .checks(ChecksStatus::new("row-1-checks", CheckState::Failure, "2 checks failing").count(2))
            .comments(4, "4 comments")
            .time(RelativeTime::new("row-1-time", "2h", "2 December 2026, 14:03"))
            .trailing(LabelTag::new("row-1-bug", "bug", forge_color(0.0)))
            .unread(true)
            .context_menu(row_menu),
        )
        .child(
            ItemRow::new(
                "row-2",
                ItemType::Issue,
                ItemState::Open,
                "Crash on start when the keychain is locked",
            )
            .source(samples::GITHUB)
            .reference("acme/widget#7")
            .author("Grace Hopper", None)
            .reason("mentioned", Tone::Info)
            .brief("You are asked whether the fix goes to 1.3")
            .comments(1, "1 comment")
            .time(RelativeTime::new("row-2-time", "5h", "2 December 2026, 11:20"))
            .selected(true),
        )
        .child(
            ItemRow::new(
                "row-3",
                ItemType::Ticket,
                ItemState::Open,
                "Release new version of the extension",
            )
            .source(samples::JIRA)
            .brief("Waiting on the 1.3 pipeline; nothing for you yet")
            .reference("KEY-1288")
            .author("Margaret Hamilton", None)
            .reason("assigned", Tone::Muted)
            .time(RelativeTime::new("row-3-time", "1d", "1 December 2026, 09:45")),
        )
        .child(
            ItemRow::new("row-4", ItemType::MergeRequest, ItemState::Merged, "Bump the toolchain")
                .source(samples::GITLAB)
                .reference("acme/infra!9")
                .meta("authored")
                .checks(ChecksStatus::new(
                    "row-4-checks",
                    CheckState::Success,
                    "All checks passed",
                ))
                .time(RelativeTime::new("row-4-time", "3d", "29 November 2026, 16:02"))
                .muted(true),
        )
        .into_any_element()
}

fn check_rows(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(
            CheckRow::new("lint", CheckState::Success, "lint")
                .detail("1m 52s")
                .steps([Segment::Passed; 6]),
        )
        .child(
            CheckRow::new("test", CheckState::Failure, "test (windows-2025)")
                .detail("failed at Run tests · 6m 03s")
                .steps([
                    Segment::Passed,
                    Segment::Passed,
                    Segment::Skipped,
                    Segment::Failed,
                    Segment::Waiting,
                ]),
        )
        .child(
            CheckRow::new("visual", CheckState::Pending, "visual")
                .detail("step 4 of 7 · 2m 10s of ~3m 50s")
                .steps([
                    Segment::Passed,
                    Segment::Passed,
                    Segment::Passed,
                    Segment::Running(0.55),
                    Segment::Waiting,
                    Segment::Waiting,
                    Segment::Waiting,
                ]),
        )
        .child(CheckRow::new("smoke", CheckState::Skipped, "smoke (macos-26)").detail("skipped"))
        .into_any_element()
}

fn comment(_: &mut Window, _: &mut App) -> AnyElement {
    Comment::new("comment", "Ada Lovelace")
        .role("Maintainer")
        .time(RelativeTime::new(
            "comment-time",
            "5 days ago",
            "27 November 2026, 10:12",
        ))
        .body(Label::new(
            "Looks good to me. The cache is invalidated on every sync round, so nothing stale shows.",
        ))
        .into_any_element()
}

/// A bot's comment named as GitLab names a project's bot, open (hovered, its reply showing) then
/// folded, as narrow as a side panel: the name gives way, cut at its end, and its role, time,
/// reply and fold keep their room.
fn comment_long_author(_: &mut Window, _: &mut App) -> AnyElement {
    const BOT: &str = "group_191354_bot_7efa53e22c1fdd8684781a8522a1658d";
    const BODY: &str = "Integration test for pr group passed.";
    let bot = |id: &'static str, folded: bool| {
        Comment::new(id, BOT)
            .role("Bot")
            .size(ControlSize::Sm)
            .time(RelativeTime::new(format!("{id}-time"), "5d", "10 December 2026, 09:12"))
            .excerpt(BODY)
            .body(Label::new(BODY))
            .action(
                Button::icon(format!("{id}-reply"), IconName::Reply, "Reply")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm),
            )
            .folded(folded)
            .on_fold("Show the bot's comment", "Fold the bot's comment", |_, _, _| {})
    };
    div()
        .w(Width::Side)
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(bot("long-open", false))
        .child(bot("long-folded", true))
        .into_any_element()
}

/// A discussion whose bots' comments are folded, the person's open: podman-desktop#20504's, a
/// real public pull request, the start of the bots' real bodies.
fn comment_folded(_: &mut Window, _: &mut App) -> AnyElement {
    let bot = |id: &'static str, author: &'static str, body: &'static str, time: RelativeTime| {
        Comment::new(id, author)
            .role("Bot")
            .size(ControlSize::Sm)
            .time(time)
            .excerpt(crate::Markdown::excerpt(body))
            .body(crate::Markdown::new(format!("{id}-body"), body))
            .folded(true)
            .on_fold(
                format!("Show {author}'s comment"),
                format!("Fold {author}'s comment"),
                |_, _, _| {},
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(bot(
            "coderabbit",
            "coderabbitai[bot]",
            include_str!("data/podman-desktop-20504-coderabbit.md"),
            RelativeTime::new("coderabbit-time", "17h", "9 December 2026, 17:58"),
        ))
        .child(bot(
            "codecov",
            "codecov[bot]",
            include_str!("data/podman-desktop-20504-codecov.md"),
            RelativeTime::new("codecov-time", "17h", "9 December 2026, 18:00"),
        ))
        .child(
            Comment::new("reply", "DeviceDidWhat")
                .size(ControlSize::Sm)
                .time(RelativeTime::new("reply-time", "40m", "10 December 2026, 10:42"))
                .on_fold(
                    "Show DeviceDidWhat's comment",
                    "Fold DeviceDidWhat's comment",
                    |_, _, _| {},
                )
                .body(Label::new(
                    "@vancura Thanks for the review Added aria-busy and aria-disabled to the button, same as \
                     the shared Button component does. Since it's in ListItemButtonIcon, the other list \
                     action buttons get it too.",
                )),
        )
        .into_any_element()
}

/// Comments a link was followed to, each between others: a short one, a long one with what goes
/// under it, a folded one, then one of the other size. The tint, whole, goes around each, so all
/// line up.
fn comment_highlighted(window: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let highlight = window.use_keyed_state("comment-highlight", cx, |_, _| crate::Highlight::new());
    let highlight = highlight.read(cx).clone();
    let comment = |id: &'static str, author: &'static str, body: &'static str| {
        Comment::new(id, author)
            .size(ControlSize::Sm)
            .time(RelativeTime::new(format!("{id}-time"), "14h", "9 December 2026, 21:10"))
            .excerpt(crate::Markdown::excerpt(body))
            .on_fold("Show the comment", "Fold the comment", |_, _, _| {})
            .body(crate::Markdown::new(format!("{id}-body"), body).home(super::live::key("acme/widget#42")))
    };
    let pointed = |comment: Comment| comment.highlighted(&highlight, "The comment the link leads to");
    div()
        .w(Width::Margin)
        .mx_auto()
        .pt(Space::Sm)
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(comment(
            "before",
            "Grace Hopper",
            "Could the cache be dropped on each sync?",
        ))
        .child(pointed(comment(
            "short",
            "Ada Lovelace",
            "Done in #40, see `cache.rs`.",
        )))
        .child(comment("between", "Grace Hopper", "Thanks! One more thing below."))
        .child(pointed(
            comment("long", "Ada Lovelace", LONG_COMMENT).footer(Label::secondary("Approved these changes")),
        ))
        .child(comment("after", "Grace Hopper", "Merging once the checks pass."))
        .child(pointed(
            comment("folded", "codecov[bot]", LONG_COMMENT).role("Bot").folded(true),
        ))
        .child(comment("last", "Grace Hopper", "Merged."))
        .child(pointed(comment("medium", "Ada Lovelace", "Thanks for the review.")).size(ControlSize::Md))
        .into_any_element()
}

/// A review's comment, longer than a page's margin is tall.
pub(super) const LONG_COMMENT: &str = "Moving `last_sync` to `state` and `reader` into `cache` makes sense. Three findings \
on `cache.rs`, `sync/round.rs` and `sync/reader.rs`:\n\n\
**1. `cache.rs` mixes what is kept with when it is dropped**\n\n\
In `crates/infra/src/cache.rs` and `crates/infra/src/sync/round.rs`:\n\n\
- `cache.rs` holds both the entries and `Cache::expire`, which reads the round's clock.\n\
- Because it reads `sync::round`, it had to go in the `sync` layer, above `reader`.\n\
- The tests of the entries then need a whole round to run.\n\n\
**2. The reader keeps a page past its round**\n\n\
`Reader::page` clones the entry, so a page read before the round and drawn after it shows what was \
there before. Keeping the round's number beside the page is enough to tell.\n\n\
**3. Nothing says why a page was dropped**\n\n\
A line in the log at `debug` would have saved an hour here.";

fn timeline_events(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .child(
            TimelineEvent::new(
                "pushed",
                IconName::GitCommitHorizontal,
                "Grace Hopper",
                "pushed 2 commits",
            )
            .time(RelativeTime::new("pushed-time", "20h", "1 December 2026, 18:26")),
        )
        .child(
            TimelineEvent::new("approved", IconName::Check, "Ada Lovelace", "approved these changes")
                .time(RelativeTime::new("approved-time", "5d", "27 November 2026, 10:12")),
        )
        .into_any_element()
}

fn card(_: &mut Window, _: &mut App) -> AnyElement {
    Card::new("card")
        .label("Brief")
        .child(Label::new("The fix is merged upstream; the backport is not started."))
        .child(Label::secondary("Written by the agent · 2 minutes ago"))
        .into_any_element()
}

fn source_marks(_: &mut Window, _: &mut App) -> AnyElement {
    let sizes = [ControlSize::Sm, ControlSize::Md, ControlSize::Lg];
    div()
        .flex()
        .gap(Space::Lg)
        .children([samples::GITHUB, samples::GITLAB, samples::JIRA].map(|source| {
            div().flex().items_center().gap(Space::Sm).children(sizes.map(|size| {
                SourceMark::new(
                    gpui_kit::ElementId::Name(format!("{}-{size:?}", source.name).into()),
                    source,
                )
                .size(size)
            }))
        }))
        .into_any_element()
}

fn agent_statuses(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .gap(Space::Lg)
        .child(AgentStatus::new("needs-you", AgentState::NeedsYou, "Needs you"))
        .child(AgentStatus::new("working", AgentState::Working, "Working"))
        .child(AgentStatus::new("done", AgentState::Done, "Ready"))
        .child(AgentStatus::new("failed", AgentState::Failed, "Failed"))
        .child(AgentStatus::new("idle", AgentState::Idle, "Idle"))
        .into_any_element()
}

fn brief(_: &mut Window, _: &mut App) -> AnyElement {
    Brief::new("brief", "Claude", "Your approval was reset by a new commit")
        .meta("brief · 2 minutes ago")
        .summary("Ada pushed 1 commit after your approval: it pins the release tag and renames two pipeline tasks.")
        .why("Why it is here: you approved it, and GitLab reset approvals on push.")
        .action("Compare with my approval", false, |_, _, _| {})
        .action("Ask Claude", false, |_, _, _| {})
        .action("Approve again", true, |_, _, _| {})
        .provenance("Only visible to you · written by claude/haiku")
        .rating("Good brief", "Bad brief", |_, _, _| {}, |_, _, _| {})
        .into_any_element()
}

/// The brief rated 👎: the question it asks, at its button, with an answer being written.
fn brief_what_was_wrong(window: &mut Window, cx: &mut App) -> AnyElement {
    let field = window.use_keyed_state("brief-wrong-field", cx, |window, cx| {
        let mut state = crate::TextareaState::new(window, cx).rows(3);
        state.set_value("It missed that the new commit only renames tasks", window, cx);
        state
    });
    Brief::new("brief", "Claude", "Your approval was reset by a new commit")
        .meta("brief · 2 minutes ago")
        .summary("Ada pushed 1 commit after your approval: it pins the release tag and renames two pipeline tasks.")
        .provenance("Only visible to you · written by claude/haiku")
        .rating("Good brief", "Bad brief", |_, _, _| {}, |_, _, _| {})
        .what_was_wrong(
            crate::WhatWasWrong::new(
                &field,
                crate::WhatWasWrongLabels {
                    title: "What was wrong?".into(),
                    field: "What was wrong".into(),
                    send: "Send".into(),
                    skip: "Skip".into(),
                },
                |_, _, _| {},
            )
            .default_open(true),
        )
        .into_any_element()
}

/// Briefs are off (no model chosen): the quiet card in the brief's place.
fn brief_off(_: &mut Window, _: &mut App) -> AnyElement {
    Brief::off("brief-off", "Briefs are off: choose a model in Settings › AI providers")
        .on_settings("Open settings", |_, _, _| {})
        .on_close("Dismiss", |_, _, _| {})
        .into_any_element()
}

/// The inbox sorted by its rules only: a quiet line under its header says why, and how to change
/// it.
fn inbox_rules_only_hint(_: &mut Window, _: &mut App) -> AnyElement {
    crate::SidePanel::new("inbox", "Inbox")
        .header(super::frame::panel(
            "inbox-header",
            "Inbox",
            Some(5),
            &[("inbox-filter", IconName::ListFilter, "Filter")],
            false,
        ))
        .notice(
            crate::Hint::new(
                "inbox-rules-only",
                "Sorted by your rules only: choose a model in Settings › AI providers",
            )
            .icon(IconName::Sparkles)
            .on_action("Open settings", |_, _, _| {})
            .on_close("Dismiss", |_, _, _| {}),
        )
        .child(super::fake::triage(true))
        .into_any_element()
}

/// A brief being written: the placeholder, before the agent answers.
fn brief_pending(_: &mut Window, _: &mut App) -> AnyElement {
    Brief::pending("brief-pending", "Writing the brief…").into_any_element()
}

fn brief_failed(_: &mut Window, _: &mut App) -> AnyElement {
    Brief::failed("brief-failed", "The brief couldn't be written")
        .on_retry("Retry", |_, _, _| {})
        .into_any_element()
}

fn messages(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let copy = |id: &'static str| Button::icon(id, IconName::Copy, "Copy");
    div()
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(
            Message::new("you", Author::You, "You")
                .time("2m")
                .body(Markdown::new(
                    "you-text",
                    "What changed in acme/infra!88 since I approved it?",
                ))
                .action(copy("you-copy")),
        )
        .child(
            Message::new("agent", Author::Agent, "Claude")
                .time("1m")
                .body(Trace::new("agent-trace", "Worked for 38s · 4 steps"))
                .body(Markdown::new(
                    "agent-text",
                    "One commit: the tag moves to **0.14.2**, and `build-image` and `sign-image` are renamed. \
                     Nothing else changed; acme/infra!103 still calls the old names.",
                ))
                .action(copy("agent-copy"))
                .action(Button::icon("agent-up", IconName::ThumbsUp, "Good answer"))
                .action(Button::icon("agent-down", IconName::ThumbsDown, "Bad answer")),
        )
        .into_any_element()
}

/// A composer about `acme/infra!88`, kept under `key`, with `text` written in it once.
fn composer_with(key: &'static str, text: &'static str, window: &mut Window, cx: &mut App) -> Entity<ComposerState> {
    super::live::install(cx);
    let state = window.use_keyed_state(key, cx, |window, cx| {
        ComposerState::new("Ask Claude about acme/infra!88", window, cx).home(super::live::key("acme/infra!88"))
    });
    if !text.is_empty() && state.read(cx).is_empty(cx) {
        state.update(cx, |state, cx| {
            state.input().update(cx, |input, cx| {
                input.set_value(text, window, cx);
                // Set while drawing, the caret stays at the start: put it after the text, where
                // typing leaves it.
                let end = u32::try_from(text.encode_utf16().count()).unwrap_or_default();
                input.set_cursor_position(Position::new(0, end), window, cx);
            });
            state.changed(cx);
        });
    }
    state
}

fn agent_menu() -> DropdownMenu {
    DropdownMenu::new(
        Button::new("agent", "Claude · Opus")
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm),
        |_, _| {
            Menu::new()
                .item(MenuItem::new("Claude").checked(true))
                .item(MenuItem::new("Codex"))
        },
    )
}

/// A session's background work, as a session has it: a command left running, a sub-task, one
/// done, one failed; the task `stopping` asked to stop, not stopped yet.
fn background(open: bool, stopping: Option<&'static str>) -> crate::BackgroundTasks {
    let task = |id: &'static str, name: &'static str, status, detail: &'static str| {
        crate::BackgroundTask::new(id, name, status)
            .detail(detail)
            .on_output("Output", |_, _, _| {})
            .on_stop("Stop", |_, _, _| {})
            .when(stopping == Some(id), |task| task.stopping("Stopping…"))
    };
    crate::BackgroundTasks::new("background", "Background")
        .summary("2 running · 1 failed")
        .open(open)
        .task(task(
            "bg-watch",
            "cargo test --workspace",
            crate::LineStatus::Running,
            "2m 10s",
        ))
        .task(task(
            "bg-merge",
            "Merge acme/infra!88 when green",
            crate::LineStatus::Running,
            "waits on 1 check",
        ))
        .task(task("bg-lint", "cargo clippy", crate::LineStatus::Done, "52s"))
        .task(task(
            "bg-e2e",
            "npm run e2e",
            crate::LineStatus::Failed,
            "exit 1 after 4m 02s",
        ))
}

/// Folded on its card above the composer: where the work stands, a spinner while it runs.
fn background_tasks_folded(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("background-composer", "", window, cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .gap(Space::Xs)
        .child(background(false, None))
        .child(Composer::new("background-box", &state, "Message to Claude", "Send", "Stop").agent(agent_menu()))
        .into_any_element()
}

/// Open, the pointer on its header's band: the band inset in the card as far from each edge.
fn background_tasks_hover(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .child(background(true, None))
        .into_any_element()
}

/// Open, a stop in flight: the first task's Stop spins, reads "Stopping…" and is disabled.
fn background_tasks_stopping(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .child(background(true, Some("bg-watch")))
        .into_any_element()
}

/// Open: each task, its state, its detail, Output and, while it runs, Stop.
fn background_tasks_open(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("background-open-composer", "", window, cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .gap(Space::Xs)
        .child(background(true, None))
        .child(Composer::new("background-open-box", &state, "Message to Claude", "Send", "Stop").agent(agent_menu()))
        .into_any_element()
}

/// Before the first message: the composer in the middle, what Claude reads above it, things to
/// ask under it.
fn conversation_start(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("start-state", "", window, cx);
    let chip = |id: &'static str, source, reference: &'static str| {
        ContextChip::new(id, reference)
            .leading(SourceMark::new(
                gpui_kit::ElementId::Name(format!("{id}-mark").into()),
                source,
            ))
            .on_remove(format!("Leave out {reference}"), |_, _, _| {})
    };
    let suggestion = |id: &'static str, text: &'static str| {
        Button::new(id, text)
            .leading_icon(IconName::Sparkles)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
    };
    crate::ConversationStart::new(
        "start",
        "Start a conversation about acme/infra#57",
        Composer::new("start-composer", &state, "Message to Claude", "Send", "Stop"),
    )
    .settings_label("Session settings")
    .setting(agent_setting())
    .context_label("Claude reads")
    .context(chip("start-57", samples::GITLAB, "acme/infra#57"))
    .context(chip("start-1288", samples::JIRA, "KEY-1288"))
    .suggestion(suggestion("start-why", "Find why the files are missing"))
    .suggestion(suggestion("start-sum", "Sum up the discussion"))
    .into_any_element()
}

/// The agent's setting: Claude chosen.
fn agent_setting() -> crate::SessionSetting {
    crate::SessionSetting::new("start-agent", "Agent", IconName::Bot, "Claude · Opus").menu(|_, _| {
        Menu::new()
            .item(MenuItem::new("Claude").checked(true))
            .item(MenuItem::new("OpenCode"))
    })
}

/// Where the session runs: `current` checked among a scratch folder and two clones.
fn place_setting(icon: IconName, current: &'static str) -> crate::SessionSetting {
    crate::SessionSetting::new("start-place", "Where it runs", icon, current).menu(move |_, _| {
        [
            "Scratch folder",
            "podman-desktop/podman-desktop",
            "podman-container-tools/podman",
        ]
        .into_iter()
        .fold(Menu::new(), |menu, place| {
            menu.item(MenuItem::new(place).checked(place == current))
        })
    })
}

fn worktree_setting() -> crate::SessionSetting {
    crate::SessionSetting::new("start-worktree", "Worktree", IconName::GitBranch, "New worktree").menu(|_, _| {
        Menu::new()
            .item(MenuItem::new("New worktree").checked(true))
            .item(MenuItem::new("Local"))
    })
}

fn start_settings(
    id: &'static str,
    place: Option<&'static str>,
    window: &mut Window,
    cx: &mut App,
) -> crate::ConversationStart {
    let state = window.use_keyed_state(SharedString::from(format!("{id}-state")), cx, |window, cx| {
        ComposerState::new("Ask Claude anything, or @ an item", window, cx)
    });
    let start = crate::ConversationStart::new(
        id,
        "Start a new session",
        Composer::new(
            SharedString::from(format!("{id}-composer")),
            &state,
            "Message to Claude",
            "Send",
            "Stop",
        ),
    )
    .settings_label("Session settings")
    .setting(agent_setting());
    match place {
        Some(place) => start
            .setting(place_setting(IconName::FolderGit2, place))
            .setting(worktree_setting()),
        None => start.setting(place_setting(IconName::Folder, "Scratch folder")),
    }
}

/// A new session, nothing made yet: under the composer, the agent, the repository it runs in and
/// how (a new worktree), each a menu.
fn conversation_start_settings(window: &mut Window, cx: &mut App) -> AnyElement {
    start_settings("start-settings", Some("podman-desktop/podman-desktop"), window, cx).into_any_element()
}

/// While the session starts, said in the composer: its settings off, their tooltip their value
/// and why (the pointer on the worktree's).
fn conversation_start_settings_disabled(window: &mut Window, cx: &mut App) -> AnyElement {
    const STARTING: &str = "Can't be changed while the session starts";
    let state = window.use_keyed_state("start-disabled-state", cx, |window, cx| {
        ComposerState::new("Ask Claude anything, or @ an item", window, cx)
    });
    crate::ConversationStart::new(
        "start-disabled",
        "Start a new session",
        Composer::new("start-disabled-composer", &state, "Message to Claude", "Send", "Stop")
            .status(ComposerStatus::progress("Starting the session…")),
    )
    .settings_label("Session settings")
    .setting(agent_setting().disabled(STARTING))
    .setting(place_setting(IconName::FolderGit2, "podman-desktop/podman-desktop").disabled(STARTING))
    .setting(worktree_setting().disabled(STARTING))
    .into_any_element()
}

/// By default: a scratch folder, no worktree to choose; what Claude reads above, things to ask
/// under the settings.
fn conversation_start_settings_scratch(window: &mut Window, cx: &mut App) -> AnyElement {
    let suggestion = |id: &'static str, text: &'static str| {
        Button::new(id, text)
            .leading_icon(IconName::Sparkles)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
    };
    start_settings("start-scratch", None, window, cx)
        .context_label("Claude reads")
        .context(
            ContextChip::new("start-scratch-20501", "podman-desktop/podman-desktop#20501")
                .leading(ItemMark::new(ItemType::PullRequest, ItemState::Open, samples::GITHUB))
                .on_remove("Leave out podman-desktop/podman-desktop#20501", |_, _, _| {}),
        )
        .suggestion(suggestion("start-scratch-review", "Review the pull request"))
        .suggestion(suggestion("start-scratch-sum", "Sum up the discussion"))
        .into_any_element()
}

/// In a column as narrow as a dialog, a long repository picked: the settings wrap, its name cut
/// in its middle.
fn conversation_start_settings_narrow(window: &mut Window, cx: &mut App) -> AnyElement {
    start_settings(
        "start-narrow",
        Some("kubernetes-sigs/cluster-api-provider-azure"),
        window,
        cx,
    )
    .into_any_element()
}

fn composer(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with(
        "composer-state",
        "Backport acme/widget#40 to 1.3 once !88 is merged, and add a line to KEY-1288 ",
        window,
        cx,
    );
    Composer::new("composer", &state, "Message to Claude", "Send", "Stop")
        .attachments(
            super::fake::fold_labels(),
            [AttachmentChip::file("file", "release.yaml")
                .detail("YAML · 2 KB")
                .on_remove("Remove release.yaml", |_, _, _| {})],
        )
        .agent(agent_menu())
        .setting(model_picker())
        .setting(session_settings())
        .usage(ContextUsage::new("usage", 124_000, 200_000, "62% of the context used").cost("$0.42"))
        .into_any_element()
}

/// Two comments of one pull request and a commit of another, their links pasted in the message.
fn composer_links(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with(
        "composer-links-state",
        "Answer https://github.com/acme/widget/pull/40#issuecomment-8011390040 as in \
         https://github.com/acme/widget/pull/40#issuecomment-8011402217 then revert \
         https://github.com/acme/widget/pull/42/changes/809ed391ac23c075a585 please",
        window,
        cx,
    );
    Composer::new("composer-links", &state, "Message to Claude", "Send", "Stop")
        .agent(agent_menu())
        .into_any_element()
}

/// What is attached before sending: a pasted screenshot, a dropped file, an image the agent
/// doesn't take (said, not dropped), and the button that attaches files.
fn composer_attachments(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with(
        "composer-attachments-state",
        "Why does the button overflow here?",
        window,
        cx,
    );
    let screenshot = || {
        gpui_kit::ImageSource::Image(std::sync::Arc::new(gpui_kit::Image::from_bytes(
            gpui_kit::ImageFormat::Png,
            include_bytes!("../../assets/samples/screenshot.png").to_vec(),
        )))
    };
    Composer::new("composer-attachments", &state, "Message to Claude", "Send", "Stop")
        .takes_attachments(true)
        .attachments(
            super::fake::fold_labels(),
            [
                AttachmentChip::image("attached-shot", "screenshot.png", screenshot())
                    .detail("PNG · 240 KB")
                    .on_remove("Remove screenshot.png", |_, _, _| {}),
                AttachmentChip::file("attached-file", "release.yaml")
                    .detail("YAML · 2 KB")
                    .on_remove("Remove release.yaml", |_, _, _| {}),
                AttachmentChip::image("attached-refused", "before-the-fix.png", screenshot())
                    .problem("This agent doesn't take images")
                    .on_remove("Remove before-the-fix.png", |_, _, _| {}),
            ],
        )
        .attach_button(
            Button::icon("attach", IconName::Plus, "Attach files")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
        )
        .agent(agent_menu())
        .into_any_element()
}

/// Send blocked while an image the agent doesn't take is attached: why shows over Send, as
/// Enter in the field shows it.
fn composer_send_blocked(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with(
        "composer-send-blocked-state",
        "Why does the button overflow here?",
        window,
        cx,
    );
    let screenshot = gpui_kit::ImageSource::Image(std::sync::Arc::new(gpui_kit::Image::from_bytes(
        gpui_kit::ImageFormat::Png,
        include_bytes!("../../assets/samples/screenshot.png").to_vec(),
    )));
    div()
        .child(
            Composer::new("composer-send-blocked", &state, "Message to Claude", "Send", "Stop")
                .takes_attachments(true)
                .attachments(
                    super::fake::fold_labels(),
                    [AttachmentChip::image("blocked-shot", "before-the-fix.png", screenshot)
                        .problem("This agent doesn't take images")
                        .on_remove("Remove before-the-fix.png", |_, _, _| {})],
                )
                .send_blocked("An image can't be sent: this agent doesn't take images")
                .show_blocked()
                .agent(agent_menu()),
        )
        .into_any_element()
}

/// A pasted screenshot and nothing written: Send sends it alone.
fn composer_attachments_only(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("composer-attachments-only-state", "", window, cx);
    let screenshot = gpui_kit::ImageSource::Image(std::sync::Arc::new(gpui_kit::Image::from_bytes(
        gpui_kit::ImageFormat::Png,
        include_bytes!("../../assets/samples/screenshot.png").to_vec(),
    )));
    Composer::new("composer-attachments-only", &state, "Message to Claude", "Send", "Stop")
        .takes_attachments(true)
        .attachments(
            super::fake::fold_labels(),
            [AttachmentChip::image("only-shot", "screenshot.png", screenshot)
                .detail("PNG · 240 KB")
                .on_remove("Remove screenshot.png", |_, _, _| {})],
        )
        .agent(agent_menu())
        .into_any_element()
}

/// Its owner clones the repository the session runs in, which can be stopped: Stop, named so,
/// in Send's place (the pointer on it, its name in its tooltip).
fn composer_progress_stop(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = window.use_keyed_state("composer-progress-stop-state", cx, |window, cx| {
        ComposerState::new("Ask Claude anything, or @ an item", window, cx)
    });
    Composer::new("composer-progress-stop", &state, "Message to Claude", "Send", "Stop")
        .status(ComposerStatus::stoppable(
            "Cloning podman-desktop/podman-desktop…",
            "Stop cloning",
        ))
        .into_any_element()
}

/// The first message written while its session starts: it waits in the field, said quietly
/// with a spinner, nothing to stop.
fn composer_progress(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with(
        "composer-progress-state",
        "Find why the release files are missing",
        window,
        cx,
    );
    Composer::new("composer-progress", &state, "Message to Claude", "Send", "Stop")
        .status(ComposerStatus::progress("Starting the session…"))
        .agent(agent_menu())
        .into_any_element()
}

/// Why the agent can't be written to, on two lines where one is too short for it and what fixes
/// it.
fn composer_unavailable(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("composer-unavailable-state", "", window, cx);
    Composer::new("composer-unavailable", &state, "Message to Claude", "Send", "Stop")
        .status(ComposerStatus::Unavailable {
            reason: "A sub-agent takes no messages of its own. Write to the session that started it.".into(),
            action: Some(
                Button::new("parent", "Open its parent")
                    .size(ControlSize::Sm)
                    .into_any_element(),
            ),
        })
        .into_any_element()
}

/// The model, in groups, as an agent offers it.
fn model_picker() -> ConfigPicker {
    let choice = |value: &str, name: &str| ConfigChoice {
        value: value.into(),
        name: name.into(),
        description: None,
    };
    ConfigPicker::new(
        "model",
        ConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: None,
            category: Some(ConfigCategory::Model),
            kind: ConfigKind::Select {
                current: "opus".into(),
                options: ConfigChoices::Grouped(vec![
                    ConfigGroup {
                        id: "latest".into(),
                        name: "Latest".into(),
                        options: vec![choice("opus", "Opus"), choice("sonnet", "Sonnet")],
                    },
                    ConfigGroup {
                        id: "fast".into(),
                        name: "Fast".into(),
                        options: vec![choice("haiku", "Haiku")],
                    },
                ]),
            },
        },
        |_, _, _| {},
    )
}

/// The options of a session but its model, as Claude offers them: a mode, an effort, two
/// switches.
fn session_options() -> Vec<ConfigOption> {
    let choice = |value: &str, name: &str| ConfigChoice {
        value: value.into(),
        name: name.into(),
        description: None,
    };
    let select = |id: &str, name: &str, category, current: &str, values: Vec<ConfigChoice>| ConfigOption {
        id: id.into(),
        name: name.into(),
        description: None,
        category: Some(category),
        kind: ConfigKind::Select {
            current: current.into(),
            options: ConfigChoices::Flat(values),
        },
    };
    let switch = |id: &str, name: &str, category, current| ConfigOption {
        id: id.into(),
        name: name.into(),
        description: None,
        category: Some(category),
        kind: ConfigKind::Boolean { current },
    };
    vec![
        select(
            "mode",
            "Mode",
            ConfigCategory::Mode,
            "auto",
            vec![
                choice("default", "Manual"),
                choice("accept-edits", "Accept edits"),
                choice("plan", "Plan"),
                choice("auto", "Auto"),
                choice("bypass", "Bypass permissions"),
            ],
        ),
        select(
            "effort",
            "Effort",
            ConfigCategory::ThoughtLevel,
            "default",
            vec![
                choice("low", "Low"),
                choice("default", "Default"),
                choice("high", "High"),
            ],
        ),
        switch("fast", "Fast mode", ConfigCategory::Speed, false),
        switch(
            "ultracode",
            "Ultracode",
            ConfigCategory::Other("ultracode".into()),
            true,
        ),
    ]
}

fn session_settings() -> ConfigMenu {
    ConfigMenu::new(
        "session-settings",
        "Session settings",
        session_options(),
        |_, _, _, _| {},
    )
}

/// The session's settings, open.
fn config_menu_open(window: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .w(rems(16.))
        .child(session_settings().preview(window, cx))
        .into_any_element()
}

fn mode_picker() -> ConfigPicker {
    ConfigPicker::new(
        "mode",
        ConfigOption {
            id: "mode".into(),
            name: "Mode".into(),
            description: None,
            category: Some(ConfigCategory::Mode),
            kind: ConfigKind::Select {
                current: "plan".into(),
                options: ConfigChoices::Flat(vec![
                    ConfigChoice {
                        value: "default".into(),
                        name: "Ask before edits".into(),
                        description: None,
                    },
                    ConfigChoice {
                        value: "plan".into(),
                        name: "Plan".into(),
                        description: None,
                    },
                ]),
            },
        },
        |_, _, _| {},
    )
}

fn config_pickers(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(Space::Xs)
        .child(model_picker())
        .child(mode_picker())
        .child(ConfigPicker::new(
            "fast",
            ConfigOption {
                id: "fast".into(),
                name: "Fast".into(),
                description: None,
                category: Some(ConfigCategory::Speed),
                kind: ConfigKind::Boolean { current: true },
            },
            |_, _, _| {},
        ))
        .into_any_element()
}

fn context_usage(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .child(ContextUsage::new("low", 18_000, 200_000, "9% of the context used"))
        .child(ContextUsage::new("high", 186_000, 200_000, "93% of the context used").cost("$1.87"))
        .child(ContextUsage::new("custom", 124_000, 200_000, "62% of the context used").warn_at(60))
        .into_any_element()
}

fn composer_commands(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("composer-commands-state", "", window, cx);
    if state.read(cx).is_empty(cx) {
        let command = |name: &str, description: &str, hint: Option<&str>| Command {
            name: name.into(),
            description: description.into(),
            input_hint: hint.map(Into::into),
        };
        state.update(cx, |state, cx| {
            state.set_commands(
                vec![
                    command("review", "Review the changes of the branch", None),
                    command(
                        "compact",
                        "Summarise the conversation to free the context",
                        Some("what to keep"),
                    ),
                    command("release-notes", "Draft the release notes", None),
                ],
                cx,
            );
            state.input().update(cx, |input, cx| {
                input.set_value("/re", window, cx);
                input.set_cursor_position(Position::new(0, 3), window, cx);
            });
            state.changed(cx);
        });
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .child(
            Composer::new("composer-commands", &state, "Message to Claude", "Send", "Stop")
                .agent(agent_menu())
                .hint("Enter to insert · Esc to close"),
        )
        .into_any_element()
}

fn composer_mention(window: &mut Window, cx: &mut App) -> AnyElement {
    let state = composer_with("composer-mention-state", "Does it wait for @rel", window, cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .child(
            Composer::new("composer-mention", &state, "Message to Claude", "Send", "Stop")
                .agent(agent_menu())
                .hint("Enter to insert · Esc to close"),
        )
        .into_any_element()
}

/// The `@` list in the app's centre at its real width: the reading column of a 1280 px window
/// beside the side panel, the margin of what is open to its right. The list stays over the
/// column, and each row's mark beside its icon.
fn composer_mention_narrow(window: &mut Window, cx: &mut App) -> AnyElement {
    use crate::theme::ActiveSurfaces as _;
    let state = composer_with("composer-mention-narrow-state", "Does it wait for @rel", window, cx);
    let margin = cx.surfaces().inline;
    div()
        .size_full()
        .flex()
        .gap(Space::Xl)
        .child(
            // 1280 px less the rail, the side panel, the margin and the gutters.
            div()
                .w(rems(408. / 14.))
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    Composer::new("composer-mention-narrow", &state, "Message to Claude", "Send", "Stop")
                        .agent(agent_menu())
                        .hint("Enter to insert · Esc to close"),
                ),
        )
        .child(div().flex_1().h_full().bg(margin))
        .into_any_element()
}

fn composer_states(window: &mut Window, cx: &mut App) -> AnyElement {
    let working = composer_with("composer-working", "", window, cx);
    let waiting = composer_with("composer-waiting", "", window, cx);
    let unavailable = composer_with("composer-unavailable", "", window, cx);
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(
            Composer::new("working", &working, "Message to Claude", "Send", "Stop")
                .status(ComposerStatus::Working)
                .agent(agent_menu()),
        )
        .child(
            Composer::new("waiting", &waiting, "Message to Claude", "Send", "Stop")
                .status(ComposerStatus::Waiting("Claude waits for your answer above".into()))
                .agent(agent_menu()),
        )
        .child(
            Composer::new("unavailable", &unavailable, "Message to Claude", "Send", "Stop").status(
                ComposerStatus::Unavailable {
                    reason: "Claude Code needs you to sign in.".into(),
                    action: Some(
                        Button::new("sign-in", "Sign in")
                            .size(ControlSize::Sm)
                            .into_any_element(),
                    ),
                },
            ),
        )
        .into_any_element()
}

/// What can be attached to a message: an image, a file, a long name cut short, and an image the
/// agent doesn't take, its reason wrapped rather than cut.
fn attachment_chips(_: &mut Window, _: &mut App) -> AnyElement {
    let screenshot = || {
        gpui_kit::ImageSource::Image(std::sync::Arc::new(gpui_kit::Image::from_bytes(
            gpui_kit::ImageFormat::Png,
            include_bytes!("../../assets/samples/screenshot.png").to_vec(),
        )))
    };
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(Space::Xs)
        .child(
            AttachmentChip::image("chip-shot", "screenshot.png", screenshot())
                .detail("PNG · 240 KB")
                .on_remove("Remove screenshot.png", |_, _, _| {}),
        )
        .child(AttachmentChip::file("chip-file", "release.yaml").detail("YAML · 2 KB"))
        .child(
            AttachmentChip::file("chip-long", "notifications-reader-cache-benchmark-results.csv")
                .detail("CSV · 1.2 MB")
                .on_remove("Remove notifications-reader-cache-benchmark-results.csv", |_, _, _| {}),
        )
        .child(
            AttachmentChip::file("chip-large", "trace.json")
                .problem("Too large to send: 25 MB, this agent takes up to 5 MB")
                .on_remove("Remove trace.json", |_, _, _| {}),
        )
        .into_any_element()
}

fn context_chips(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .gap(Space::Xs)
        .child(ContextChip::new("pr", "acme/widget#42").leading(SourceMark::new("pr-mark", samples::GITHUB)))
        .child(ContextChip::new("ticket", "KEY-1288").leading(SourceMark::new("ticket-mark", samples::JIRA)))
        .child(ContextChip::new("file", "release.yaml"))
        .into_any_element()
}

fn item_marks(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .gap(Space::Lg)
        .child(ItemMark::new(ItemType::PullRequest, ItemState::Open, samples::GITHUB))
        .child(ItemMark::new(
            ItemType::MergeRequest,
            ItemState::Merged,
            samples::GITLAB,
        ))
        .child(ItemMark::new(ItemType::Issue, ItemState::Open, samples::GITHUB))
        .child(ItemMark::new(ItemType::Ticket, ItemState::Open, samples::JIRA))
        .into_any_element()
}

fn linked_items(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::ListPane)
        .flex()
        .flex_col()
        .child(
            LinkedItem::new(
                "linked-42",
                ItemMark::new(ItemType::PullRequest, ItemState::Merged, samples::GITHUB),
                "acme/widget#42",
                "Add a cache in front of the notifications reader",
            )
            .relation("fixes"),
        )
        .child(
            LinkedItem::new(
                "linked-45",
                ItemMark::new(ItemType::PullRequest, ItemState::Open, samples::GITHUB),
                "acme/widget#45",
                "Backport the cache to 1.3",
            )
            .relation("backport"),
        )
        .child(LinkedItem::new(
            "linked-88",
            ItemMark::new(ItemType::MergeRequest, ItemState::Open, samples::GITLAB),
            "acme/infra!88",
            "Add the 1.3 release files",
        ))
        .into_any_element()
}

/// A linked row with "Open in the browser" and its menu shown on hover and focus, as in a
/// session's Linked list.
fn hover_row(
    id: &'static str,
    reference: &str,
    state: ItemState,
    relation: Option<&'static str>,
    title: &'static str,
) -> LinkedItem {
    let mut row = LinkedItem::new(
        id,
        ItemMark::new(ItemType::PullRequest, state, samples::GITHUB),
        reference.to_owned(),
        title,
    );
    if let Some(relation) = relation {
        row = row.relation(relation);
    }
    row.on_click(|_, _, _| {})
        .context_menu(super::fake::item_menu)
        .hover_action(
            Button::icon(
                format!("{id}-browse"),
                IconName::ExternalLink,
                format!("Open {reference} in the browser"),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm),
        )
        .hover_action(DropdownMenu::new(
            Button::icon(format!("{id}-more"), IconName::Ellipsis, format!("More on {reference}"))
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm),
            super::fake::item_menu,
        ))
}

/// The items linked to podman-desktop#19939, real and public: the fix and its backport. The
/// pointer rests on the first row ([`pointer`](super::pointer)): its "Open in the browser" and
/// its menu show; the other row's are hidden, their place kept.
fn linked_items_hover(_: &mut Window, _: &mut App) -> AnyElement {
    let row = |id: &'static str, number: u32, relation: &'static str, title: &'static str| {
        hover_row(
            id,
            &format!("podman-desktop/podman-desktop#{number}"),
            ItemState::Merged,
            Some(relation),
            title,
        )
    };
    crate::ItemGroup::new("linked-hover", "Linked items")
        .w_full()
        .item(row(
            "hover-20063",
            20063,
            "fixed by",
            "fix(extension/podman): warn when WSL is too old for the installed Podman version",
        ))
        .item(row(
            "hover-20170",
            20170,
            "backport",
            "fix(extension/podman): warn when WSL is too old for the installed Podman version (backport #20063)",
        ))
        .into_any_element()
}

/// References longer than a narrow Linked list, real and public: each is cut (…) before the row's
/// end, and before its actions where they show. The pointer rests on the first row
/// ([`pointer`](super::pointer)); the second has its actions hidden, their place kept.
fn linked_items_long(_: &mut Window, _: &mut App) -> AnyElement {
    let row = |id: &'static str, number: u32, title: &'static str| {
        hover_row(
            id,
            &format!("podman-desktop/extension-kubernetes-dashboard#{number}"),
            ItemState::Merged,
            None,
            title,
        )
    };
    crate::ItemGroup::new("linked-long", "Linked items")
        .w_full()
        .item(row(
            "long-1633",
            1633,
            "build(deps): Bump cronstrue from 3.64.0 to 3.66.0",
        ))
        .item(row(
            "long-1634",
            1634,
            "chore(eslint): remove prefer-promise-reject-errors, now in the shared config",
        ))
        .into_any_element()
}

fn linked_items_long_tip(_: &mut Window, _: &mut App) -> AnyElement {
    let row = |id: &'static str, number: u32, title: &'static str| {
        hover_row(
            id,
            &format!("podman-desktop/extension-kubernetes-dashboard#{number}"),
            ItemState::Merged,
            None,
            title,
        )
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .items_end()
        .child(
            crate::ItemGroup::new("linked-long-tip", "Linked items")
                .w(rems(22.))
                .item(row(
                    "tip-1633",
                    1633,
                    "build(deps): Bump cronstrue from 3.64.0 to 3.66.0",
                ))
                .item(
                    row(
                        "tip-1634",
                        1634,
                        "chore(eslint): remove prefer-promise-reject-errors, now in the shared config",
                    )
                    .show_tip(true),
                ),
        )
        .into_any_element()
}

/// Where the user writes to the agent.
/// What a composer's owner says about sending: Send blocked, a message waiting for its session.
fn composer_sending_stories() -> Vec<Story> {
    vec![
        Story {
            component: "SessionSetting",
            name: "conversation-start-settings-disabled",
            size: size(rems(48.), rems(14.)),
            render: conversation_start_settings_disabled,
        },
        Story {
            component: "Composer",
            name: "composer-progress-stop",
            size: size(rems(48.), rems(9.)),
            render: composer_progress_stop,
        },
        Story {
            component: "Composer",
            name: "composer-send-blocked",
            size: size(rems(48.), rems(14.)),
            render: composer_send_blocked,
        },
        Story {
            component: "Composer",
            name: "composer-attachments-only",
            size: size(rems(48.), rems(10.)),
            render: composer_attachments_only,
        },
        Story {
            component: "Composer",
            name: "composer-progress",
            size: size(rems(48.), rems(9.)),
            render: composer_progress,
        },
        Story {
            component: "Composer",
            name: "composer-unavailable",
            size: size(rems(32.), rems(6.)),
            render: composer_unavailable,
        },
    ]
}

fn composer_stories() -> Vec<Story> {
    vec![
        Story {
            component: "Composer",
            name: "composer",
            size: size(rems(48.), rems(12.)),
            render: composer,
        },
        Story {
            component: "Composer",
            name: "composer-links",
            size: size(rems(48.), rems(9.)),
            render: composer_links,
        },
        Story {
            component: "Composer",
            name: "composer-attachments",
            size: size(rems(48.), rems(12.)),
            render: composer_attachments,
        },
        Story {
            component: "Composer",
            name: "composer-mention",
            size: size(rems(48.), rems(20.)),
            render: composer_mention,
        },
        Story {
            component: "Composer",
            name: "composer-mention-narrow",
            size: size(rems(42.), rems(20.)),
            render: composer_mention_narrow,
        },
        Story {
            component: "Composer",
            name: "composer-commands",
            size: size(rems(48.), rems(20.)),
            render: composer_commands,
        },
        Story {
            component: "ConfigPicker",
            name: "config-pickers",
            size: size(rems(36.), rems(3.)),
            render: config_pickers,
        },
        Story {
            component: "ConfigMenu",
            name: "config-menu",
            size: size(rems(20.), rems(24.)),
            render: config_menu_open,
        },
        Story {
            component: "ContextUsage",
            name: "context-usage",
            size: size(rems(20.), rems(7.)),
            render: context_usage,
        },
        Story {
            component: "ConversationStart",
            name: "conversation-start",
            size: size(rems(48.), rems(18.)),
            render: conversation_start,
        },
        Story {
            component: "SessionSetting",
            name: "conversation-start-settings",
            size: size(rems(48.), rems(14.)),
            render: conversation_start_settings,
        },
        Story {
            component: "ConversationStart",
            name: "conversation-start-settings-scratch",
            size: size(rems(48.), rems(18.)),
            render: conversation_start_settings_scratch,
        },
        Story {
            component: "ConversationStart",
            name: "conversation-start-settings-narrow",
            size: size(rems(35.), rems(14.)),
            render: conversation_start_settings_narrow,
        },
        Story {
            component: "Composer",
            name: "composer-states",
            size: size(rems(48.), rems(22.)),
            render: composer_states,
        },
    ]
}

/// A session's background work, on its card above the composer.
fn background_stories() -> Vec<Story> {
    vec![
        Story {
            component: "BackgroundTasks",
            name: "background-tasks",
            size: size(rems(48.), rems(14.)),
            render: background_tasks_folded,
        },
        Story {
            component: "BackgroundTask",
            name: "background-tasks-open",
            size: size(rems(48.), rems(22.)),
            render: background_tasks_open,
        },
        Story {
            component: "BackgroundTask",
            name: "background-tasks-stopping",
            size: size(rems(48.), rems(16.)),
            render: background_tasks_stopping,
        },
        Story {
            component: "BackgroundTasks",
            name: "background-tasks-hover",
            size: size(rems(48.), rems(16.)),
            render: background_tasks_hover,
        },
    ]
}

/// The parts of an agent's turn.
fn turn_stories() -> Vec<Story> {
    vec![
        Story {
            component: "QuestionForm",
            name: "question-form",
            size: size(rems(40.), rems(44.)),
            render: question_form,
        },
        Story {
            component: "QuestionForm",
            name: "question-forms",
            size: size(rems(40.), rems(48.)),
            render: question_forms,
        },
        Story {
            component: "ChoiceCard",
            name: "choice-cards",
            size: size(rems(32.), rems(26.)),
            render: choice_cards,
        },
        Story {
            component: "Conversation",
            name: "conversation",
            size: size(rems(48.), rems(42.)),
            render: conversation,
        },
        Story {
            component: "Conversation",
            name: "conversation-earlier",
            size: size(rems(48.), rems(16.)),
            render: conversation_earlier,
        },
        Story {
            component: "TraceLine",
            name: "tool-calls",
            size: size(rems(40.), rems(26.)),
            render: tool_calls,
        },
        Story {
            component: "Plan",
            name: "plan",
            size: size(rems(32.), rems(12.)),
            render: plan,
        },
        Story {
            component: "Confirmation",
            name: "confirmations",
            size: size(rems(40.), rems(18.)),
            render: confirmations,
        },
        Story {
            component: "Confirmation",
            name: "confirmation-long-command",
            size: size(rems(40.), rems(37.)),
            render: confirmation_long_command,
        },
    ]
}

/// A tool call as an agent reports it.
fn call(id: &str, kind: ToolKind, status: ToolStatus, title: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        title: Some(title.into()),
        kind: Some(kind),
        status: Some(status),
        ..ToolCall::default()
    }
}

fn located(mut call: ToolCall, files: &[(&str, Option<u32>)]) -> ToolCall {
    call.locations = Some(
        files
            .iter()
            .map(|(path, line)| Location {
                path: path.into(),
                line: *line,
            })
            .collect(),
    );
    call
}

/// A running turn whose commands are far longer than the column: each line one line, cut, the
/// running one too.
fn trace_long_commands(_: &mut Window, _: &mut App) -> AnyElement {
    const COMMAND: &str = "cd ~/worktrees/widget-0; run=$(gh pr checks 285 --repo acme/widget --json name,link \
        --jq '.[] | select(.name==\"check\").link'); gh run view $run --repo acme/widget --log-failed | head -40";
    // A command of several lines, as a heredoc: shown as one line too.
    const MULTI: &str = "cat > notes.txt <<EOF\nfirst line\nsecond line\nEOF";
    let command = |id: &'static str, status| {
        let text = if id == "pending" { MULTI } else { COMMAND };
        let mut command = call(id, ToolKind::Execute, status, text);
        command.raw_input = Some(format!(r#"{{"command":{text:?}}}"#));
        command
    };
    Trace::new("long", "Working · 40s")
        .running(true)
        .line(TraceLine::tool_call(
            "done",
            &command("done", ToolStatus::Completed),
            None,
        ))
        .line(TraceLine::tool_call(
            "running",
            &command("running", ToolStatus::InProgress),
            None,
        ))
        .line(TraceLine::tool_call(
            "pending",
            &command("pending", ToolStatus::Pending),
            None,
        ))
        .into_any_element()
}

fn trace(_: &mut Window, _: &mut App) -> AnyElement {
    let mut diff = call(
        "diff",
        ToolKind::Execute,
        ToolStatus::Completed,
        "Ran git diff --stat HEAD~1",
    );
    diff.raw_input = Some(r#"{"command":"git diff --stat HEAD~1"}"#.into());
    diff.content = Some(vec![ToolContent::Text(
        "```\n package.json | 2 +-\n 1 file changed\n```".into(),
    )]);
    div()
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(
            Trace::new("running", "Working · 12s")
                .running(true)
                .line(TraceLine::new("thought", "Thought for 5s", LineStatus::Done).icon(IconName::Brain))
                .line(TraceLine::tool_call(
                    "read",
                    &located(
                        call("read", ToolKind::Read, ToolStatus::Completed, "Read the reader"),
                        &[("/src/reader.rs", None)],
                    ),
                    None,
                ))
                .line(TraceLine::tool_call("diff", &diff, None).default_open(true))
                .line(TraceLine::tool_call(
                    "test",
                    &call(
                        "test",
                        ToolKind::Execute,
                        ToolStatus::InProgress,
                        "Running cargo test -p reader",
                    ),
                    None,
                )),
        )
        .child(Trace::new("folded", "Worked for 1m 12s · 9 steps"))
        .into_any_element()
}

/// A turn that read images: how many beside its summary, folded or not; each small at the end of
/// its step's line, a wide one and a tall one cropped, one whose pixels have not come muted.
fn trace_images(_: &mut Window, cx: &mut App) -> AnyElement {
    let shot = gpui_kit::Image::from_bytes(
        gpui_kit::ImageFormat::Png,
        include_bytes!("../../assets/samples/screenshot.png").to_vec(),
    )
    .to_image_data(cx.svg_renderer())
    .expect("the sample screenshot");
    let thumbnail = |id: &'static str, natural: (i32, i32), here: bool| {
        let shot = here.then(|| shot.clone());
        crate::ImageThumbnail::new(
            id,
            "Preview the image",
            size(natural.0.into(), natural.1.into()),
            move |_, _, _| shot.clone(),
            |_, _, _| {},
        )
    };
    let read = |id: &'static str, name: &'static str| {
        TraceLine::new(id, "Read", LineStatus::Done)
            .icon(IconName::Image)
            .description(name)
    };
    let count = |id: &'static str| {
        Button::new(id, "3")
            .accessible_name("Preview 3 images")
            .leading_icon(IconName::Image)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .text_color(cx.theme().muted_foreground)
    };
    div()
        .flex()
        .flex_col()
        .gap(Space::Lg)
        .child(Trace::new("images-folded", "Worked for 3m 48s · 4 steps").trailing(count("folded-count")))
        .child(
            Trace::new("images-open", "Worked for 3m 48s · 4 steps")
                .default_open(true)
                .trailing(count("open-count"))
                .line(read("wide", "panorama.png").trailing(thumbnail("wide-image", (384, 128), true)))
                .line(
                    TraceLine::new("edited", "Edited", LineStatus::Done)
                        .icon(IconName::FilePen)
                        .description("providers.rs"),
                )
                .line(
                    read("two", "phone.png, panel.png")
                        .trailing(thumbnail("tall-image", (128, 256), true))
                        .trailing(thumbnail("coming-image", (192, 128), false)),
                )
                .line(
                    read(
                        "long",
                        "a-screenshot-with-a-name-far-too-long-for-the-line-it-is-on-which-gives-way.png",
                    )
                    .trailing(thumbnail("long-image", (192, 128), true)),
                ),
        )
        .into_any_element()
}

fn tool_calls(_: &mut Window, _: &mut App) -> AnyElement {
    let mut edit = located(
        call("edit", ToolKind::Edit, ToolStatus::Completed, "Edited the reader"),
        &[("/src/reader.rs", Some(42)), ("/src/cache.rs", None)],
    );
    edit.content = Some(vec![
        ToolContent::Diff {
            path: "/src/reader.rs".into(),
            old_text: Some("fn read() {\n    fetch()\n}\n".into()),
            new_text: "fn read() {\n    cache.get_or(fetch)\n}\n".into(),
        },
        ToolContent::Diff {
            path: "/src/cache.rs".into(),
            old_text: None,
            new_text: "pub struct Cache;\nimpl Cache {}\n".into(),
        },
    ]);
    let mut install = call(
        "install",
        ToolKind::Execute,
        ToolStatus::Failed,
        "Ran pnpm install --frozen-lockfile",
    );
    install.raw_input = Some(r#"{"command":"pnpm install --frozen-lockfile"}"#.into());
    install.content = Some(vec![ToolContent::Text(
        "`ERR_PNPM_OUTDATED_LOCKFILE`: the lockfile is not up to date with `package.json`.".into(),
    )]);
    div()
        .flex()
        .flex_col()
        .child(TraceLine::tool_call("edit", &edit, None).default_open(true))
        .child(TraceLine::tool_call("install", &install, None).default_open(true))
        .child(TraceLine::tool_call(
            "search",
            &call(
                "search",
                ToolKind::Search,
                ToolStatus::Completed,
                "Searched for build-image",
            ),
            None,
        ))
        .child(TraceLine::tool_call(
            "fetch",
            &call("fetch", ToolKind::Fetch, ToolStatus::Pending, "Fetch the release notes"),
            None,
        ))
        .child(TraceLine::tool_call(
            "delete",
            &call("delete", ToolKind::Delete, ToolStatus::Paused, "Delete the old cache"),
            None,
        ))
        .child(TraceLine::tool_call(
            "move",
            &call(
                "move",
                ToolKind::Move,
                ToolStatus::Cancelled,
                "Move cache.rs into reader/",
            ),
            None,
        ))
        .into_any_element()
}

/// The last page of a long conversation, which fits: the button that loads the earlier one.
fn conversation_earlier(window: &mut Window, cx: &mut App) -> AnyElement {
    let rows = window.use_keyed_state("conversation-earlier-state", cx, |_, cx| {
        MessageScrollerState::new(2, cx)
    });
    Conversation::new(
        "conversation-earlier",
        &rows,
        "Jump to latest",
        |index, _, _| match index {
            0 => Message::new("you", Author::You, "You")
                .time("3m")
                .body(Markdown::new("ask", "And backport it to 1.3."))
                .into_any_element(),
            _ => Message::new("agent", Author::Agent, "Claude")
                .time("2m")
                .body(Markdown::new(
                    "answer",
                    "Done: cache-1.3 is pushed, and the pipeline is running.",
                ))
                .into_any_element(),
        },
    )
    .earlier("Load earlier messages", |_, _, _| {})
    .into_any_element()
}

/// A running turn: the user asked, the agent plans, asks to push, and works.
fn conversation(window: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let rows = window.use_keyed_state("conversation-state", cx, |_, cx| MessageScrollerState::new(4, cx));
    Conversation::new("conversation", &rows, "Jump to latest", |index, _, _| match index {
        0 => Marker::divider("today", "Today").into_any_element(),
        1 => Message::new("you", Author::You, "You")
            .time("3m")
            .body(Markdown::new(
                "ask",
                "Add a cache in front of the notifications reader, and backport it to 1.3 (see acme/widget#7).",
            ))
            .into_any_element(),
        2 => {
            let mut push = call(
                "push",
                ToolKind::Execute,
                ToolStatus::Paused,
                "git push origin cache-1.3",
            );
            push.raw_input = Some(r#"{"command":"git push origin cache-1.3"}"#.into());
            Message::new("agent", Author::Agent, "Claude")
                .time("2m")
                .body(plan_of_the_turn())
                .body(
                    Confirmation::new("push", "Claude wants to run a command")
                        .tool(TraceLine::tool_call("push-call", &push, None))
                        .option("Allow once", PermissionKind::AllowOnce, |_, _, _| {})
                        .option("Reject", PermissionKind::RejectOnce, |_, _, _| {}),
                )
                .into_any_element()
        }
        _ => Marker::working("working", "Waiting for you · 1m 40s").into_any_element(),
    })
    .into_any_element()
}

fn plan_of_the_turn() -> Plan {
    Plan::new("turn-plan", "Plan")
        .entry("Add a cache, emptied on each sync round", PlanStatus::Completed)
        .entry("Push the branch and open the pull request", PlanStatus::InProgress)
        .entry("Backport it to 1.3", PlanStatus::Pending)
}

/// The words of the question forms.
fn question_labels() -> QuestionLabels {
    QuestionLabels {
        submit: "Send".into(),
        decline: "Decline".into(),
        dismiss: "Not now".into(),
        required: "required".into(),
        unknown: "This field can't be shown here".into(),
    }
}

fn field(key: &str, title: &str, description: Option<&str>, required: bool, kind: FieldKind) -> QuestionField {
    QuestionField {
        key: key.into(),
        title: Some(title.into()),
        description: description.map(Into::into),
        required,
        kind,
    }
}

fn option(value: &str, title: &str, description: Option<&str>) -> ChoiceOption {
    ChoiceOption {
        value: value.into(),
        title: Some(title.into()),
        description: description.map(Into::into),
    }
}

fn question(id: u64, message: &str, fields: Vec<QuestionField>) -> Question {
    Question {
        id: RequestId(id),
        session: None,
        tool_call: None,
        message: message.into(),
        fields,
    }
}

/// A question of every kind of field.
fn question_form(window: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let state = window.use_keyed_state("question-form-state", cx, |window, cx| {
        QuestionFormState::new(
            question(
                1,
                "Before I open the backport of acme/widget#42, a few details:",
                vec![
                    field(
                        "branch",
                        "Target branch",
                        Some("The release branch to backport to."),
                        true,
                        FieldKind::Text {
                            format: None,
                            min_length: Some(1),
                            max_length: None,
                            default: Some("release-1.3".into()),
                        },
                    ),
                    field(
                        "reviewers",
                        "Reviewers",
                        None,
                        false,
                        FieldKind::Number {
                            integer: true,
                            minimum: Some(1.),
                            maximum: Some(3.),
                            default: Some(1.),
                        },
                    ),
                    field(
                        "draft",
                        "Open it as a draft",
                        None,
                        false,
                        FieldKind::Boolean { default: Some(true) },
                    ),
                    field(
                        "checks",
                        "Checks to wait for",
                        Some("Pick the ones the backport must pass before merging."),
                        false,
                        FieldKind::Choice {
                            options: vec![
                                option("unit", "Unit tests", None),
                                option("e2e", "End-to-end tests", Some("Slow: about 20 minutes.")),
                                option("lint", "Lint", None),
                            ],
                            multiple: true,
                            min_items: None,
                            max_items: None,
                            default: vec!["unit".into(), "lint".into()],
                        },
                    ),
                ],
            ),
            window,
            cx,
        )
    });
    QuestionForm::new("question-form", &state, question_labels()).into_any_element()
}

/// A question of one choice, with keys; one whose answer was refused; one answered; one this
/// version cannot show in full.
fn question_forms(window: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let choice = window.use_keyed_state("question-choice", cx, |window, cx| {
        QuestionFormState::new(
            question(
                2,
                "Shall I fix acme/infra!103?",
                vec![field(
                    "how",
                    "How",
                    None,
                    true,
                    FieldKind::Choice {
                        options: vec![
                            option("push", "Push the fix to its branch", Some("It is your merge request.")),
                            option(
                                "comment",
                                "Comment with the fix",
                                Some("For Grace, its author, to apply."),
                            ),
                        ],
                        multiple: false,
                        min_items: None,
                        max_items: None,
                        default: vec!["push".into()],
                    },
                )],
            ),
            window,
            cx,
        )
    });
    let refused = window.use_keyed_state("question-refused", cx, |window, cx| {
        QuestionFormState::new(
            question(
                3,
                "Where should I send the summary?",
                vec![field(
                    "email",
                    "E-mail",
                    None,
                    true,
                    FieldKind::Text {
                        format: Some(TextFormat::Email),
                        min_length: None,
                        max_length: None,
                        default: None,
                    },
                )],
            ),
            window,
            cx,
        )
    });
    // Submitted empty, once: the question's check says what is missing.
    let submitted = window.use_keyed_state("question-refused-submitted", cx, |_, _| false);
    if !*submitted.read(cx) {
        submitted.update(cx, |submitted, _| *submitted = true);
        refused.update(cx, |state, cx| state.submit(cx));
    }
    let unknown = window.use_keyed_state("question-unknown", cx, |window, cx| {
        QuestionFormState::new(
            question(
                4,
                "Pick a colour for the label.",
                vec![field(
                    "colour",
                    "Colour",
                    None,
                    true,
                    FieldKind::Other { raw: "{}".into() },
                )],
            ),
            window,
            cx,
        )
    });
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(QuestionForm::new("question-choice", &choice, question_labels()))
        .child(QuestionForm::new("question-refused", &refused, question_labels()))
        .child(
            QuestionForm::new("question-answered", &choice, question_labels())
                .answer("Sent · Push the fix to its branch · 2m"),
        )
        .child(QuestionForm::new("question-unknown", &unknown, question_labels()))
        .into_any_element()
}

fn choice_cards(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Sm)
        .child(
            ChoiceCard::new("one", "Push the fix to its branch")
                .description("It is your merge request.")
                .selected(true)
                .key("a"),
        )
        .child(ChoiceCard::new("two", "Comment with the fix").key("b"))
        .child(
            ChoiceCard::new(
                "long",
                "Backport the fix to every maintained release branch — 1.1, 1.2 and 1.3 — then open one pull \
                 request per branch, each linked to the original",
            )
            .key("c"),
        )
        .child(ChoiceCard::new("three", "Unit tests").multiple(true).selected(true))
        .child(
            ChoiceCard::new("four", "End-to-end tests")
                .description("Slow: about 20 minutes.")
                .multiple(true),
        )
        .into_any_element()
}

fn plan(_: &mut Window, _: &mut App) -> AnyElement {
    Plan::new("plan", "Plan")
        .entry("Read how the reader fetches notifications", PlanStatus::Completed)
        .entry("Add a cache, emptied on each sync round", PlanStatus::Completed)
        .entry("Run the reader's tests on main and 1.3", PlanStatus::InProgress)
        .entry("Open the pull request and its backport", PlanStatus::Pending)
        .into_any_element()
}

fn confirmations(_: &mut Window, _: &mut App) -> AnyElement {
    let mut push = call(
        "push",
        ToolKind::Execute,
        ToolStatus::Paused,
        "git push origin cache-1.3",
    );
    push.raw_input = Some(r#"{"command":"git push origin cache-1.3"}"#.into());
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(
            Confirmation::new("waiting", "Claude wants to run a command")
                .tool(TraceLine::tool_call("push", &push, None))
                .option("Allow once", PermissionKind::AllowOnce, |_, _, _| {})
                .option("Always allow git push", PermissionKind::AllowAlways, |_, _, _| {})
                .option("Reject", PermissionKind::RejectOnce, |_, _, _| {}),
        )
        .child(Confirmation::new("answered", "Claude wanted to edit 2 files").answer("Allowed once · 2m"))
        .into_any_element()
}

/// An agent that gives the command itself as its title: several lines, some longer than the card,
/// one without a space to break at; and an option naming a long command.
fn confirmation_long_command(_: &mut Window, _: &mut App) -> AnyElement {
    let command = "cd ~/projects/widget\n\
                   sed -i 's/const TOKENS: [&str; 9]/const TOKENS: [&str; 10]/' src/tokens.rs src/stories/tokens.rs tests/tokens.rs\n\
                   ls target/tmp/visual/actual/confirmation-long-command-light.png,target/tmp/visual/actual/confirmation-long-command-dark.png\n\
                   cargo test --features test-support";
    let mut run = call("run", ToolKind::Execute, ToolStatus::Paused, command);
    run.raw_input = Some(serde_json::json!({ "command": command }).to_string());
    Confirmation::new("waiting", command)
        .tool(TraceLine::tool_call("run", &run, None))
        .option("Allow once", PermissionKind::AllowOnce, |_, _, _| {})
        .option(
            "Always allow sed -i, ls target/tmp/visual/actual and cargo test --features test-support in ~/projects/widget",
            PermissionKind::AllowAlways,
            |_, _, _| {},
        )
        .option("Reject", PermissionKind::RejectOnce, |_, _, _| {})
        .into_any_element()
}

fn markers(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .child(Marker::new("earlier", IconName::ArrowUp, "Scroll up for earlier messages").on_click(|_, _, _| {}))
        .child(Marker::new("branch", IconName::GitBranch, "Switched to cache-1.3"))
        .child(Marker::new("pushed", IconName::GitCommitHorizontal, "Ada pushed 1 commit").time("20m"))
        .child(Marker::divider("compacted", "Conversation compacted"))
        .child(Marker::new("explored", IconName::Search, "Explored 4 files"))
        .child(Marker::working("working", "Working · 12s"))
        .into_any_element()
}

fn questionnaire(window: &mut Window, cx: &mut App) -> AnyElement {
    let other = window.use_keyed_state("question-other", cx, |window, cx| {
        InputState::new(window, cx).placeholder("Something else…")
    });
    Questionnaire::new("question", "Where should the fix go?")
        .progress("Question 1 of 2")
        .description("The crash is on main and in 1.3.")
        .choice("Main only", Some("The next release ships it."))
        .choice(
            "Main and 1.3",
            Some("A backport to the 1.3 branch, as its own pull request."),
        )
        .choice("1.3 only", Some("A hotfix; main gets it through the next merge."))
        .selected(Some(1))
        .other(&other, "Something else…")
        .next("Next", |_, _, _| {})
        .into_any_element()
}

fn session_rows(_: &mut Window, _: &mut App) -> AnyElement {
    div()
        .w(Width::ListPane)
        .flex()
        .flex_col()
        .gap(Space::Xxs)
        .child(
            SessionRow::new("needs", "acme/infra!88", AgentState::NeedsYou, "Needs you")
                .about(ItemMark::new(ItemType::MergeRequest, ItemState::Open, samples::GITLAB))
                .last("Shall I fix acme/infra!103?")
                .unread(true)
                .selected(true),
        )
        .child(
            SessionRow::new("working", "Cache for the reader", AgentState::Working, "Working")
                .last("Checks running on acme/widget#42"),
        )
        .child(
            SessionRow::new("done", "KEY-1288", AgentState::Done, "Ready")
                .about(ItemMark::new(ItemType::Ticket, ItemState::Open, samples::JIRA))
                .last("Release notes drafted"),
        )
        .child(
            SessionRow::new("failed", "Mirror's e2e tests", AgentState::Failed, "Failed")
                .last("The worktree could not be created")
                .unread(true),
        )
        .child(
            SessionRow::new("ended", "Triage of last week", AgentState::Done, "Ended")
                .last("Nine items labelled")
                .muted(true),
        )
        .into_any_element()
}

/// Every sample item, in its state; and an item nobody knows, which stays text.
const REFERENCES: [&str; 6] = [
    "acme/widget#42",
    "acme/widget#40",
    "acme/widget#7",
    "acme/infra!88",
    "acme/infra!103",
    "KEY-1288",
];

fn item_chips(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(Space::Sm)
        .children(REFERENCES.map(|reference| ItemChip::new(reference, super::live::key(reference), reference)))
        .child(ItemChip::new(
            "unknown",
            gargouille_model::ItemKey::issue("github", "github.com", "acme/other", 1),
            "acme/other#1",
        ))
        .into_any_element()
}

/// Every thing a link points at in an item, as its chip says it, beside what follows the item in
/// the link; and an anchor no source knows, the item's alone.
const LINKS: [(&str, &str); 11] = [
    ("acme/widget#40", ""),
    ("acme/widget#40", "#issuecomment-8011390040"),
    ("acme/widget#40", "#discussion_r4855242152"),
    ("acme/widget#40", "#pullrequestreview-3920174455"),
    ("acme/widget#40", "/changes"),
    ("acme/widget#40", "/changes#diff-ee9a522875130ee9"),
    ("acme/widget#40", "/changes/809ed391ac23c075a585"),
    ("acme/widget#40", "/commits"),
    ("acme/infra!88", "#note_2741093356"),
    ("KEY-1288", "?focusedCommentId=16543210"),
    ("acme/widget#40", "#some-anchor"),
];

fn item_chip_links(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    div()
        .flex()
        .flex_col()
        .gap(Space::Xs)
        .children(LINKS.map(|(reference, tail)| {
            let url = format!("{}{tail}", super::live::url(reference));
            div()
                .flex()
                .items_center()
                .gap(Space::Md)
                .child(div().flex().w(Width::Dock).flex_shrink_0().child(ItemChip::new(
                    gpui_kit::ElementId::Name(url.clone().into()),
                    super::live::key(reference),
                    url,
                )))
                .child(Label::code(tail))
        }))
        .into_any_element()
}

fn item_cards(_: &mut Window, cx: &mut App) -> AnyElement {
    super::live::install(cx);
    let theme_border = gpui_kit::component::ActiveTheme::theme(cx).border;
    div()
        .flex()
        .flex_col()
        .gap(Space::Md)
        .children(["acme/widget#40", "acme/infra!103", "KEY-1288"].map(|reference| {
            let item = crate::live::snapshot(&super::live::key(reference), cx).expect("a sample item");
            div()
                .w(Width::HoverCard)
                .p(Space::Md)
                .border_1()
                .border_color(theme_border)
                .child(ItemCard::new(reference, item))
        }))
        .into_any_element()
}
