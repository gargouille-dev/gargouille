//! A session's conversation as rows: built from the entries its model holds when they change
//! (never in `render`), drawn with `gargouille-ui`'s turn components.
//!
//! The user's messages and the agent's are [`Message`]s; what the agent did between them (its
//! thoughts, tool calls, terminals) is one [`Trace`]; plans, permission requests, questions,
//! notices, compactions and what the user did on an item (a [`Marker`] with when) have a row each.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gargouille_model::agent::{
    CloseReason, CompactionStatus, Entry, MessageRole, NoticeSeverity, PermissionAnswer, PermissionRequest, Plan,
    PromptBlock, Question, QuestionAnswer, RequestId, SessionKey, SessionSummary, StartSteps, ToolCall,
    ToolCallContent, ToolKind, ToolStatus, TranscriptEntry, is_file_uri, is_image_file,
};
use gargouille_model::{Container, ItemKey, Timestamp, UserAction};
use gargouille_ui::theme::ActiveColors as _;
use gargouille_ui::tokens::ControlSize;
use gargouille_ui::{
    AttachmentChip, Author, Button, ButtonVariant, Confirmation, ContextChip, IconName, ImageThumbnail, ItemMark,
    LineStatus, Markdown, Marker, Message, QuestionForm, QuestionFormState, QuestionLabels, Trace, TraceLine,
    tool_icon,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, DevicePixels, ElementId, Entity, Image, ListOffset, Pixels, SharedString, Size,
    TestSupportExt as _, WeakEntity, Window,
};

use super::attachments::{self, SentAttachment};
use super::panel::SessionPanel;
use super::start_steps::{Standing, steps_card};
use crate::parts::images::preview::{Gallery, Shows};
use crate::parts::images::{Files, Folders, Origin};
use crate::parts::item::{BriefCard, EventShown, ItemPanel, Lead};
use crate::text;

/// One row of a conversation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ConvRow {
    /// Before the first entry held: earlier ones may be read.
    Earlier {
        /// They are being read.
        loading: bool,
    },
    /// The user's message, the items it gave the agent (links to their pages: each one's name
    /// and address), and what it attached.
    User {
        seq: i64,
        text: SharedString,
        links: Vec<(SharedString, SharedString)>,
        attachments: Vec<SentAttachment>,
    },
    /// The agent's message.
    Agent { seq: i64, text: SharedString },
    /// What the agent did between two messages: its thoughts, tool calls, terminals.
    Trace {
        seq: i64,
        steps: Vec<TranscriptEntry>,
        /// The turn still runs and this is its last part.
        running: bool,
    },
    /// A plan the agent wrote in Markdown. Its checklist is above the composer instead.
    Plan { seq: i64, content: SharedString },
    /// A permission the agent asks for.
    Permission {
        seq: i64,
        request: Box<PermissionRequest>,
        answer: Option<PermissionAnswer>,
        closed: Option<CloseReason>,
    },
    /// A question the agent asks.
    Question {
        seq: i64,
        question: Box<Question>,
        answer: Option<QuestionAnswer>,
        closed: Option<CloseReason>,
        form: Option<Entity<QuestionFormState>>,
    },
    /// Something to know, on a line of its own.
    Note {
        seq: i64,
        icon: IconName,
        text: SharedString,
    },
    /// What the user did on an item the session is about or links (the item named when it is
    /// not the conversation's own), and when.
    Event {
        seq: i64,
        at: Timestamp,
        icon: IconName,
        text: SharedString,
    },
    /// The conversation was compacted.
    Compaction { seq: i64, text: SharedString },
    /// What happened to the item the conversation is about, as its source tells: the `n`-th of
    /// its events, before its brief.
    Happened(usize, EventShown),
    /// The brief of the item the conversation is about, as far as its height goes. The card is
    /// the item panel's, drawn as it is now.
    Brief(BriefCard),
    /// How the session's first message started it, step by step, right under that message.
    Started(StartSteps),
    /// The agent works.
    Working,
}

impl ConvRow {
    /// Whether it is a request still waiting for the user.
    pub(crate) fn waits(&self) -> bool {
        match self {
            Self::Permission { answer, closed, .. } => answer.is_none() && closed.is_none(),
            Self::Question { answer, closed, .. } => answer.is_none() && closed.is_none(),
            _ => false,
        }
    }
}

/// The requests of `entries` still waiting for the user.
pub(crate) fn waiting(entries: &[TranscriptEntry]) -> HashSet<RequestId> {
    entries
        .iter()
        .filter_map(|entry| match &entry.entry {
            Entry::Permission {
                request,
                answer: None,
                closed: None,
            } => Some(request.id),
            Entry::Question {
                question,
                answer: None,
                closed: None,
            } => Some(question.id),
            _ => None,
        })
        .collect()
}

/// Whether a request of `entries` waits for the user.
pub(crate) fn waits(entries: &[TranscriptEntry]) -> bool {
    entries.iter().any(|entry| {
        matches!(
            entry.entry,
            Entry::Permission {
                answer: None,
                closed: None,
                ..
            } | Entry::Question {
                answer: None,
                closed: None,
                ..
            }
        )
    })
}

/// The rows of `entries`: `more_before` when earlier ones may be read (`loading` while they
/// are), `running` while a turn runs; question forms from `forms`, by request.
pub(crate) fn rows(
    entries: &[TranscriptEntry],
    more_before: bool,
    loading: bool,
    running: bool,
    forms: &HashMap<RequestId, Entity<QuestionFormState>>,
    named: &dyn Fn(&ItemKey) -> Option<SharedString>,
) -> Vec<ConvRow> {
    let mut rows = Vec::new();
    if more_before {
        rows.push(ConvRow::Earlier { loading });
    }
    let mut steps: Vec<TranscriptEntry> = Vec::new();
    let flush = |steps: &mut Vec<TranscriptEntry>, rows: &mut Vec<ConvRow>| {
        if let Some(first) = steps.first() {
            rows.push(ConvRow::Trace {
                seq: first.seq,
                steps: std::mem::take(steps),
                running: false,
            });
        }
    };
    for entry in entries {
        match &entry.entry {
            // Above the composer (`super::plan`): it neither shows here nor parts the steps around it.
            Entry::Plan {
                plan: Plan::Items(_), ..
            } => continue,
            Entry::Message {
                role: MessageRole::Thought,
                ..
            }
            | Entry::ToolCall(_)
            | Entry::Terminal(_) => {
                steps.push(entry.clone());
                continue;
            }
            _ => flush(&mut steps, &mut rows),
        }
        rows.push(row_of(entry, forms, named));
    }
    flush(&mut steps, &mut rows);
    if running {
        if let Some(ConvRow::Trace { running, .. }) = rows.last_mut() {
            *running = true;
        } else {
            rows.push(ConvRow::Working);
        }
    }
    rows
}

/// `rows` with how the session started (`start`) under the user's first message; as they are when
/// it is not held yet (`more_before`: earlier entries may be read), or nothing was kept of it.
pub(crate) fn started(mut rows: Vec<ConvRow>, start: Option<&StartSteps>, more_before: bool) -> Vec<ConvRow> {
    let Some(start) = start.filter(|_| !more_before) else {
        return rows;
    };
    if let Some(at) = rows.iter().position(|row| matches!(row, ConvRow::User { .. })) {
        rows.insert(at + 1, ConvRow::Started(start.clone()));
    }
    rows
}

/// `rows` led by what leads the item's timeline (`lead`): its events, then its brief when there
/// is one, before the turns, after the marker of earlier ones.
pub(crate) fn lead(mut rows: Vec<ConvRow>, lead: Lead) -> Vec<ConvRow> {
    let at = usize::from(matches!(rows.first(), Some(ConvRow::Earlier { .. })));
    let events = lead
        .events
        .into_iter()
        .enumerate()
        .map(|(n, event)| ConvRow::Happened(n, event));
    let leading: Vec<ConvRow> = events.chain(lead.brief.map(ConvRow::Brief)).collect();
    rows.splice(at..at, leading);
    rows
}

/// `lead` without the source's events the conversation tells already (`entries`): each act of the
/// user's on `home` it holds (a session's item event: "You approved") is the one source event of
/// the same act by the user nearest to it in time, told once, among the turns where it happened.
pub(crate) fn untold(mut lead: Lead, entries: &[TranscriptEntry], home: Option<&ItemKey>) -> Lead {
    let Some(home) = home else { return lead };
    for entry in entries {
        let Entry::ItemEvent(event) = &entry.entry else {
            continue;
        };
        if &event.item != home {
            continue;
        }
        let nearest = lead
            .events
            .iter()
            .enumerate()
            .filter(|(_, shown)| shown.by_me && shown.what.is_act(&event.action))
            .min_by_key(|(_, shown)| (shown.at.0 - entry.at.0).abs())
            .map(|(at, _)| at);
        if let Some(at) = nearest {
            lead.events.remove(at);
        }
    }
    lead
}

/// What leads `rows`, as [`lead`] put it.
pub(crate) fn led_by(rows: &[ConvRow]) -> Lead {
    let mut led = Lead::default();
    for row in rows.iter().skip_while(|row| matches!(row, ConvRow::Earlier { .. })) {
        match row {
            ConvRow::Happened(_, event) => led.events.push(event.clone()),
            ConvRow::Brief(drawn) => {
                led.brief = Some(*drawn);
                break;
            }
            _ => break,
        }
    }
    led
}

/// The row of `entry`, one that is not a step of a trace.
fn row_of(
    entry: &TranscriptEntry,
    forms: &HashMap<RequestId, Entity<QuestionFormState>>,
    named: &dyn Fn(&ItemKey) -> Option<SharedString>,
) -> ConvRow {
    let seq = entry.seq;
    match &entry.entry {
        Entry::Message {
            role, text, content, ..
        } => message_row(seq, *role, text, content),
        Entry::Plan {
            plan: Plan::Markdown { content, .. },
            ..
        } => ConvRow::Plan {
            seq,
            content: content.clone().into(),
        },
        Entry::Permission {
            request,
            answer,
            closed,
        } => ConvRow::Permission {
            seq,
            request: Box::new(request.clone()),
            answer: answer.clone(),
            closed: *closed,
        },
        Entry::Question {
            question,
            answer,
            closed,
        } => ConvRow::Question {
            seq,
            form: forms.get(&question.id).cloned(),
            question: Box::new(question.clone()),
            answer: answer.clone(),
            closed: *closed,
        },
        Entry::Notice {
            severity,
            title,
            description,
        } => ConvRow::Note {
            seq,
            icon: match severity {
                NoticeSeverity::Warning | NoticeSeverity::Error => IconName::CircleAlert,
                NoticeSeverity::Info | NoticeSeverity::Other(_) => IconName::Info,
            },
            text: description
                .as_ref()
                .map_or_else(|| title.clone(), |description| format!("{title}: {description}"))
                .into(),
        },
        Entry::Compaction { status, .. } => ConvRow::Compaction {
            seq,
            text: text(match status {
                CompactionStatus::InProgress => "session.compaction.running",
                CompactionStatus::Completed => "session.compaction.done",
                CompactionStatus::Failed => "session.compaction.failed",
                CompactionStatus::Cancelled | CompactionStatus::Other(_) => "session.compaction.stopped",
            }),
        },
        Entry::SessionMessage { .. } => ConvRow::Note {
            seq,
            icon: IconName::MessageCircle,
            text: text("session.between"),
        },
        Entry::ItemEvent(event) => ConvRow::Event {
            seq,
            at: entry.at,
            icon: event_icon(&event.action),
            text: event_text(&event.action, named(&event.item).as_deref()),
        },
        Entry::Plan {
            plan: Plan::Items(_), ..
        }
        | Entry::ToolCall(_)
        | Entry::Terminal(_) => unreachable!("left out or gathered above"),
    }
}

/// The row of message `seq`, by `role`: its `text`, the items its prompt's `content` gave
/// (chips), what the user attached (chips) and anything else it held, named.
fn message_row(seq: i64, role: MessageRole, text: &str, content: &[PromptBlock]) -> ConvRow {
    let mut shown = text.to_owned();
    // The items given, as chips under it (an item embedded with its link is that chip); a link
    // to a file is an attachment.
    let links: Vec<(SharedString, SharedString)> = content
        .iter()
        .filter_map(|block| match block {
            PromptBlock::ResourceLink { name, uri, .. } if !is_file_uri(uri) => {
                Some((SharedString::from(name.clone()), SharedString::from(uri.clone())))
            }
            _ => None,
        })
        .collect();
    let pages: Vec<&str> = links.iter().map(|(_, uri)| uri.as_ref()).collect();
    // What the user attached, as chips under it: images, files embedded or linked.
    let attached = match role {
        MessageRole::User => attachments::sent(content, &pages),
        _ => Vec::new(),
    };
    // Anything else a prompt held besides text, named: its payload is read apart.
    for named in content
        .iter()
        .enumerate()
        .filter(|(index, block)| match block {
            PromptBlock::ResourceLink { .. } => false,
            PromptBlock::Resource { uri, .. } if pages.contains(&uri.as_str()) => false,
            _ => !attached.iter().any(|sent| sent.index == *index),
        })
        .filter_map(|(_, block)| block_name(block))
    {
        shown.push_str("\n\n_");
        shown.push_str(&named);
        shown.push('_');
    }
    match role {
        MessageRole::User => ConvRow::User {
            seq,
            text: shown.into(),
            links,
            attachments: attached,
        },
        _ => ConvRow::Agent {
            seq,
            text: shown.into(),
        },
    }
}

/// The items a message gave the agent, as the chips the conversation's start showed: each with
/// its mark when the app knows the item.
fn given(seq: i64, links: &[(SharedString, SharedString)], cx: &mut App) -> impl IntoElement + use<> {
    let chips: Vec<ContextChip> = links
        .iter()
        .enumerate()
        .map(|(index, (name, uri))| {
            let chip = ContextChip::new(ElementId::Name(format!("given-{seq}-{index}").into()), name.clone());
            // The item it names, by its reference or its page.
            let known = [name, uri]
                .into_iter()
                .find_map(|said| {
                    gargouille_ui::live::find_references(said, None, cx)
                        .into_iter()
                        .find(|(range, _)| range.len() == said.len())
                })
                .and_then(|(_, key)| gargouille_ui::live::snapshot(&key, cx));
            match known {
                Some(item) => {
                    let chip = chip.leading(ItemMark::new(item.item_type, item.state, item.source));
                    match item.words {
                        Some(words) => chip.words(words),
                        None => chip,
                    }
                }
                None => chip,
            }
        })
        .collect();
    gpui_kit::div()
        .flex()
        .flex_wrap()
        .gap(gargouille_ui::tokens::Space::Xs)
        .pt(gargouille_ui::tokens::Space::Xs)
        .children(chips)
}

/// The images of the user's message `seq`, opened together: those `said` shows, then those it
/// `attached`, once read. With them, where each attached one is among what shows them, by its
/// block.
fn message_images(
    seq: i64,
    said: &SharedString,
    attached: &[SentAttachment],
    context: &Context,
) -> (Gallery, HashMap<usize, usize>) {
    let mut places = HashMap::new();
    let mut shows = vec![Shows::Text {
        text: said.clone(),
        home: context.about.clone(),
        files: None,
    }];
    for sent in attached.iter().filter(|sent| sent.image) {
        if let Some(image) = context.images.get(&(seq, sent.index)) {
            places.insert(sent.index, shows.len());
            shows.push(Shows::Image {
                name: sent.name.clone(),
                origin: Origin::Held(Arc::clone(image)),
            });
        }
    }
    (Gallery::new(shows), places)
}

/// What a message attached, as the chips the composer showed: an image as its thumbnail once
/// read, which opens it among the message's (`gallery`, at its place in `places`).
fn sent(
    seq: i64,
    attached: &[SentAttachment],
    gallery: &Gallery,
    places: &HashMap<usize, usize>,
    context: &Context,
) -> impl IntoElement + use<> {
    let chips: Vec<AttachmentChip> = attached
        .iter()
        .map(|sent| {
            let id = ElementId::Name(format!("sent-{seq}-{}", sent.index).into());
            let image = context.images.get(&(seq, sent.index));
            match (image, places.get(&sent.index)) {
                (Some(image), Some(place)) => {
                    let (gallery, place) = (gallery.clone(), *place);
                    AttachmentChip::image(id, sent.name.clone(), Arc::clone(image)).on_open(
                        rust_i18n::t!("session.attachment.open", name = sent.name).into_owned(),
                        move |_, window, cx| gallery.open(place, 0, window, cx),
                    )
                }
                _ => AttachmentChip::file(id, sent.name.clone()),
            }
            .detail(sent.detail.clone())
        })
        .collect();
    gpui_kit::div()
        .flex()
        .flex_wrap()
        .gap(gargouille_ui::tokens::Space::Xs)
        .pt(gargouille_ui::tokens::Space::Xs)
        .children(chips)
}

/// What a prompt's block other than text is, in a few words: its kind and name.
fn block_name(block: &PromptBlock) -> Option<String> {
    let (kind, name) = match block {
        PromptBlock::Text(_) => return None,
        PromptBlock::ResourceLink { name, .. } => ("session.block.link", name.clone()),
        PromptBlock::Image { uri, .. } => ("session.block.image", uri.clone().unwrap_or_default()),
        PromptBlock::Resource { uri, .. } => ("session.block.resource", uri.clone()),
        PromptBlock::Audio { mime_type, .. } => ("session.block.audio", mime_type.clone()),
    };
    Some(format!("{} {name}", text(kind)).trim_end().to_owned())
}

/// How the scroller's rows change from `old` to `new`: the range replaced and how many rows
/// replace it (the rows both start and end with stay, so the reader's place stays).
pub(crate) fn splice(old: &[ConvRow], new: &[ConvRow]) -> Option<(std::ops::Range<usize>, usize)> {
    if old == new {
        return None;
    }
    let prefix = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    Some((prefix..old.len() - suffix, new.len() - prefix - suffix))
}

/// Where the reader at `top` of `old` is in `new`, rows having come before: on the same row, as
/// far into it (on the first entry held when they were on the marker, the item's events or its
/// brief above it, which stay on top). `None` when no row they saw is in `new`.
pub(crate) fn kept_place(old: &[ConvRow], new: &[ConvRow], top: ListOffset) -> Option<ListOffset> {
    let on_top = |row: &ConvRow| matches!(row, ConvRow::Earlier { .. } | ConvRow::Happened(..) | ConvRow::Brief(_));
    let (from, offset_in_item) = if old.get(top.item_ix).is_some_and(on_top) {
        let held = old.iter().skip(top.item_ix).take_while(|row| on_top(row)).count();
        (top.item_ix + held, Pixels::ZERO)
    } else {
        (top.item_ix, top.offset_in_item)
    };
    // The row itself; a trace the new rows extended is not equal: the next one, from its top.
    old.iter().enumerate().skip(from).take(8).find_map(|(at, row)| {
        let found = new.iter().position(|candidate| candidate == row)?;
        Some(ListOffset {
            item_ix: found,
            offset_in_item: if at == from { offset_in_item } else { Pixels::ZERO },
        })
    })
}

/// What a row draws with: the session's words and what its handlers act on.
pub(crate) struct Context {
    pub(crate) session: SessionKey,
    pub(crate) agent: SharedString,
    /// The item the session is about.
    pub(crate) about: Option<ItemKey>,
    /// Where bare references are read ([`SessionModel::home`]).
    ///
    /// [`SessionModel::home`]: crate::state::SessionModel::home
    pub(crate) home: Option<Container>,
    /// The folders the agent's texts may show files from ([`shown_from`]).
    pub(crate) folders: Folders,
    pub(crate) panel: WeakEntity<SessionPanel>,
    /// Tool calls' bodies read so far, by entry.
    pub(crate) bodies: HashMap<i64, ToolCallContent>,
    /// What answering a request said went wrong, by request.
    pub(crate) refused: HashMap<RequestId, SharedString>,
    /// The item panel whose brief leads the conversation, in an item's tab.
    pub(crate) brief: Option<Entity<ItemPanel>>,
    /// The images the user's messages sent, read so far, by entry and block.
    pub(crate) images: HashMap<(i64, usize), Arc<Image>>,
}

/// Draws `row`.
pub(crate) fn render(row: &ConvRow, context: &Rc<Context>, window: &mut Window, cx: &mut App) -> AnyElement {
    match row {
        ConvRow::Earlier { loading } => Marker::divider(
            "session-earlier",
            text(if *loading {
                "session.earlier.loading"
            } else {
                "session.earlier"
            }),
        )
        .into_any_element(),
        ConvRow::User {
            seq,
            text: said,
            links,
            attachments,
        } => {
            let (gallery, places) = message_images(*seq, said, attachments, context);
            let mut message = Message::new(entry_id("message", *seq), Author::You, text("session.you"))
                .body(shown_text(entry_id("text", *seq), said.clone(), &gallery, context, cx));
            if !links.is_empty() {
                message = message.body(given(*seq, links, cx));
            }
            if !attachments.is_empty() {
                message = message.body(sent(*seq, attachments, &gallery, &places, context));
            }
            message.into_any_element()
        }
        ConvRow::Agent { seq, text: said } => {
            Message::new(entry_id("message", *seq), Author::Agent, context.agent.clone())
                .body(markdown(*seq, said, context, cx))
                .into_any_element()
        }
        ConvRow::Trace { seq, steps, running } => trace(*seq, steps, *running, context, window, cx).into_any_element(),
        ConvRow::Plan { seq, content } => markdown_plan(*seq, content, context, cx).into_any_element(),
        ConvRow::Permission {
            seq,
            request,
            answer,
            closed,
        } => permission(*seq, request, answer.as_ref(), *closed, context).into_any_element(),
        ConvRow::Question {
            seq,
            question,
            answer,
            closed,
            form,
        } => match form {
            Some(form) => {
                let mut view = QuestionForm::new(entry_id("question", *seq), form, question_labels());
                if let Some(home) = &context.home {
                    view = view.home(home.clone());
                }
                if let Some(said) = answered_question(answer.as_ref(), *closed) {
                    view = view.answer(said);
                }
                let refused = context
                    .refused
                    .get(&question.id)
                    .filter(|_| answer.is_none() && closed.is_none())
                    .cloned();
                gpui_kit::div()
                    .flex()
                    .flex_col()
                    .gap(gargouille_ui::tokens::Space::Xs)
                    .child(view)
                    .children(refused.map(|refused| refusal((entry_id("question", *seq), "refused").into(), refused)))
                    .into_any_element()
            }
            None => Marker::new(
                entry_id("question", *seq),
                IconName::MessageCircle,
                question.message.clone(),
            )
            .into_any_element(),
        },
        ConvRow::Note { seq, icon, text: said } => {
            Marker::new(entry_id("note", *seq), *icon, said.clone()).into_any_element()
        }
        ConvRow::Event { seq, at, icon, text } => Marker::new(entry_id("event", *seq), *icon, text.clone())
            .time(crate::common::words::short_time(*at, Timestamp::now()))
            .into_any_element(),
        ConvRow::Compaction { seq, text: said } => {
            Marker::divider(entry_id("compaction", *seq), said.clone()).into_any_element()
        }
        ConvRow::Happened(n, event) => event.marker(*n, Timestamp::now()).into_any_element(),
        ConvRow::Brief(_) => context
            .brief
            .as_ref()
            .and_then(|panel| ItemPanel::brief(panel, cx))
            .unwrap_or_else(|| gpui_kit::div().into_any_element()),
        ConvRow::Started(steps) => steps_card(
            "session-steps",
            steps,
            &Standing::Started,
            Some(&context.agent),
            Timestamp::now(),
        )
        .into_any_element(),
        ConvRow::Working => Marker::working("session-working", text("session.working")).into_any_element(),
    }
}

/// What the user did (`action`), in their conversation: "You approved"; on `item`, named when it
/// is not the conversation's own: "You approved acme/widget#12".
fn event_text(action: &UserAction, item: Option<&str>) -> SharedString {
    let key = match action {
        UserAction::Approved => "session.event.approved",
        UserAction::RequestedChanges => "session.event.requested_changes",
        UserAction::Reviewed => "session.event.reviewed",
        UserAction::Commented => "session.event.commented",
        UserAction::Replied => "session.event.replied",
        UserAction::Merged { into: Some(_) } => "session.event.merged_into",
        UserAction::Merged { into: None } => "session.event.merged",
        UserAction::ReranChecks => "session.event.reran_checks",
        UserAction::UpdatedBranch => "session.event.updated_branch",
        UserAction::MarkedReady => "session.event.marked_ready",
        UserAction::Closed => "session.event.closed",
        UserAction::Moved { .. } => "session.event.moved",
        UserAction::MarkedDone => "session.event.marked_done",
    };
    let (base, to) = match action {
        UserAction::Merged { into: Some(base) } => (base.as_str(), ""),
        UserAction::Moved { to } => ("", to.as_str()),
        _ => ("", ""),
    };
    let said = if let Some(item) = item {
        rust_i18n::t!(&format!("{key}.item"), item = item, base = base, to = to)
    } else {
        rust_i18n::t!(key, base = base, to = to)
    };
    said.into_owned().into()
}

/// The icon of what the user did (`action`), as the item's page shows it where it can.
fn event_icon(action: &UserAction) -> IconName {
    match action {
        UserAction::Approved => IconName::Check,
        UserAction::RequestedChanges => IconName::FileDiff,
        UserAction::Reviewed => IconName::Eye,
        UserAction::Commented => IconName::MessageCircle,
        UserAction::Replied => IconName::Reply,
        UserAction::Merged { .. } => IconName::GitMerge,
        UserAction::ReranChecks => IconName::RefreshCw,
        UserAction::UpdatedBranch => IconName::GitBranch,
        UserAction::MarkedReady => IconName::GitPullRequest,
        UserAction::Closed => IconName::CircleSlash,
        UserAction::Moved { .. } => IconName::ArrowRight,
        UserAction::MarkedDone => IconName::CircleCheck,
    }
}

/// The id of entry `seq`'s element of `kind`.
fn entry_id(kind: &str, seq: i64) -> ElementId {
    ElementId::Name(format!("session-{kind}-{seq}").into())
}

/// The plan of entry `seq`, written as Markdown ([`agent_text`]).
fn markdown_plan(seq: i64, plan: &SharedString, context: &Context, cx: &App) -> Markdown {
    agent_text(entry_id("plan", seq), seq, plan.clone(), context, cx)
}

/// What was said in entry `seq` ([`agent_text`]).
fn markdown(seq: i64, said: &SharedString, context: &Context, cx: &App) -> Markdown {
    agent_text(entry_id("text", seq), seq, said.clone(), context, cx)
}

/// Markdown the agent wrote in entry `seq` (a message, a plan, a thought), its images opened together: those on
/// the web, and the files it shows.
fn agent_text(
    id: impl Into<ElementId>,
    seq: i64,
    said: impl Into<SharedString>,
    context: &Context,
    cx: &App,
) -> Markdown {
    let said = said.into();
    let gallery = Gallery::new([Shows::Text {
        text: said.clone(),
        home: context.about.clone(),
        files: Some(Files {
            folders: Arc::clone(&context.folders),
            entry: (context.session, seq),
        }),
    }]);
    shown_text(id, said, &gallery, context, cx)
}

/// Markdown of the conversation: its bare references read in the session's repository, its images
/// drawn through the app's ([`crate::parts::images`]) and opened among `gallery`'s, whose first text it
/// is.
fn shown_text(
    id: impl Into<ElementId>,
    said: SharedString,
    gallery: &Gallery,
    context: &Context,
    cx: &App,
) -> Markdown {
    Markdown::new(id, said)
        .when_some(gallery.loader(0, cx), Markdown::images)
        .when_some(context.home.clone(), Markdown::home)
}

/// A tool call with its body, when it was read.
fn with_body(seq: i64, call: &ToolCall, context: &Context) -> ToolCall {
    let mut call = call.clone();
    if let Some(body) = context.bodies.get(&seq) {
        if call.content.is_none() {
            call.content.clone_from(&body.content);
        }
        if call.raw_input.is_none() {
            call.raw_input.clone_from(&body.raw_input);
        }
    }
    call
}

/// The image files `call` says it read or edited, once it has, each once (a call may name a file
/// for each part of it): an agent says which files a tool call works on (ACP's locations), a
/// command does not say what it wrote.
pub(super) fn images_of(call: &ToolCall) -> Vec<&Path> {
    let told = call.status == Some(ToolStatus::Completed) && matches!(call.kind, Some(ToolKind::Read | ToolKind::Edit));
    let mut images = Vec::new();
    for location in call.locations.iter().flatten().filter(|_| told) {
        let path = location.path.as_path();
        if is_image_file(path) && !images.contains(&path) {
            images.push(path);
        }
    }
    images
}

/// The folders an agent's texts may show files from: those its session works in, and the
/// system's temporary one, where agents write what is not the user's to keep.
pub(super) fn shown_from(session: Option<&SessionSummary>) -> Folders {
    let temporary = std::env::temp_dir();
    // What an agent calls the temporary folder, whatever this app was given as its own.
    let unix = Path::new("/tmp");
    let mut folders = Vec::new();
    if cfg!(unix) && temporary != unix {
        folders.push(unix.to_owned());
    }
    folders.push(temporary);
    if let Some(session) = session {
        folders.push(session.folder.clone());
        folders.extend(session.additional_directories.iter().cloned());
    }
    folders.into()
}

/// The images the agent read or edited in a trace's steps, opened together.
struct Reported {
    /// Each once, in the order of the steps, and its size: those that are here, so none whose
    /// file is gone or is no image.
    images: Vec<(PathBuf, SharedString, Size<DevicePixels>)>,
    gallery: Gallery,
}

impl Reported {
    /// Those of `steps`, for the view being drawn.
    fn of(steps: &[TranscriptEntry], window: &Window, cx: &mut App) -> Self {
        let mut images: Vec<(PathBuf, SharedString, Size<DevicePixels>)> = Vec::new();
        for step in steps {
            let Entry::ToolCall(call) = &step.entry else { continue };
            for path in images_of(call) {
                if images.iter().any(|(known, ..)| known == path) {
                    continue;
                }
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
                let size = crate::parts::images::size_of(&Origin::File(path.to_owned()), window, cx);
                if let (Some(name), Some(size)) = (name, size) {
                    images.push((path.to_owned(), name.into(), size));
                }
            }
        }
        let gallery = Gallery::new(images.iter().map(|(path, name, _)| Shows::Image {
            name: name.clone(),
            origin: Origin::File(path.clone()),
        }));
        Self { images, gallery }
    }

    /// How many there are, beside the trace's summary: opens the first. `None` without any.
    fn count(&self, seq: i64, cx: &App) -> Option<Button> {
        let count = self.images.len();
        let said = match count {
            0 => return None,
            1 => text("session.trace.image"),
            _ => rust_i18n::t!("session.trace.images", count = count).into_owned().into(),
        };
        let gallery = self.gallery.clone();
        Some(
            Button::new(entry_id("trace-images", seq), count.to_string())
                .accessible_name(said.clone())
                .tooltip(said)
                .leading_icon(IconName::Image)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .text_color(cx.colors().muted_foreground)
                .on_click(move |_, window, cx| gallery.open(0, 0, window, cx)),
        )
    }

    /// Those of `call`, step `seq`, small, for the end of its line: each opens itself among all.
    fn thumbnails(&self, seq: i64, call: &ToolCall) -> Vec<ImageThumbnail> {
        images_of(call)
            .into_iter()
            .filter_map(|path| {
                let at = self.images.iter().position(|(known, ..)| known == path)?;
                let (_, name, size) = &self.images[at];
                let (origin, gallery) = (Origin::File(path.to_owned()), self.gallery.clone());
                Some(ImageThumbnail::new(
                    (entry_id("step-image", seq), at.to_string()),
                    rust_i18n::t!("session.attachment.open", name = name).into_owned(),
                    *size,
                    move |size, window, cx| crate::parts::images::pixels_of(&origin, size, window, cx),
                    move |_, window, cx| gallery.open(at, 0, window, cx),
                ))
            })
            .collect()
    }
}

/// What the agent did between two messages, line by line.
fn trace(
    seq: i64,
    steps: &[TranscriptEntry],
    running: bool,
    context: &Context,
    window: &Window,
    cx: &mut App,
) -> Trace {
    let reported = Reported::of(steps, window, cx);
    let summary = if running {
        text("session.trace.running")
    } else {
        match steps.len() {
            1 => text("session.trace.step"),
            count => rust_i18n::t!("session.trace.steps", count = count).into_owned().into(),
        }
    };
    let lines = steps.iter().map(|step| {
        let id = entry_id("step", step.seq);
        match &step.entry {
            Entry::ToolCall(call) => {
                let line = TraceLine::tool_call(id, &with_body(step.seq, call, context), context.home.as_ref());
                let thumbnails = reported.thumbnails(step.seq, call);
                let line = if thumbnails.is_empty() {
                    line
                } else {
                    line.icon(IconName::Image)
                };
                thumbnails.into_iter().fold(line, TraceLine::trailing)
            }
            Entry::Message { text: thought, .. } => {
                TraceLine::new(id.clone(), text("session.thought"), LineStatus::Done)
                    .icon(IconName::Brain)
                    .detail(agent_text((id, "text"), step.seq, thought.clone(), context, cx))
            }
            Entry::Terminal(terminal) => {
                let line = TraceLine::new(
                    id,
                    terminal.command.clone().unwrap_or_else(|| terminal.id.clone()),
                    if terminal.exit.is_some() {
                        LineStatus::Done
                    } else {
                        LineStatus::Running
                    },
                )
                .icon(tool_icon(ToolKind::Execute));
                // How it ended: on its own, or stopped.
                match &terminal.exit {
                    Some(exit) => line.description(super::background::exit_said(exit)),
                    None => line,
                }
            }
            _ => TraceLine::new(id, SharedString::default(), LineStatus::Done),
        }
    });
    let trace = lines
        .fold(Trace::new(entry_id("trace", seq), summary), Trace::line)
        .running(running)
        .default_open(running);
    match reported.count(seq, cx) {
        Some(count) => trace.trailing(count),
        None => trace,
    }
}

/// A permission the agent asks for: what it wants to do, and its options while it waits.
fn permission(
    seq: i64,
    request: &PermissionRequest,
    answer: Option<&PermissionAnswer>,
    closed: Option<CloseReason>,
    context: &Rc<Context>,
) -> impl IntoElement {
    let title = request.title.clone().map_or_else(
        || {
            rust_i18n::t!("session.permission.title", agent = context.agent)
                .into_owned()
                .into()
        },
        SharedString::from,
    );
    let id = entry_id("permission", seq);
    let mut view = Confirmation::new(id.clone(), title);
    if let Some(call) = &request.tool_call {
        view = view.tool(TraceLine::tool_call((id.clone(), "tool"), call, context.home.as_ref()));
    } else if let Some(command) = &request.command {
        view = view.tool(
            TraceLine::new((id.clone(), "tool"), command.command.clone(), LineStatus::Paused)
                .icon(tool_icon(ToolKind::Execute)),
        );
    }
    match answered_permission(request, answer, closed) {
        Some(said) => view = view.answer(said),
        None => {
            for option in &request.options {
                let (panel, request_id, option_id) = (context.panel.clone(), request.id, option.id.clone());
                view = view.option(option.name.clone(), option.kind, move |_, _, cx| {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.answer_permission(request_id, PermissionAnswer::Selected(option_id.clone()), cx);
                    });
                });
            }
        }
    }
    let refused = context
        .refused
        .get(&request.id)
        .filter(|_| answer.is_none() && closed.is_none())
        .cloned();
    gpui_kit::div()
        .flex()
        .flex_col()
        .gap(gargouille_ui::tokens::Space::Xs)
        .child(view)
        .children(refused.map(|refused| refusal((id, "refused").into(), refused)))
}

/// What refused an answer, under its request: an alert, found by its id and named by its words.
fn refusal(id: ElementId, said: SharedString) -> impl IntoElement {
    gpui_kit::div()
        .id(id.clone())
        .test_support()
        .role(gpui_kit::Role::Alert)
        .aria_label(said.clone())
        .child(gargouille_ui::Alert::new(
            (id, "alert"),
            gargouille_ui::AlertVariant::Destructive,
            said,
        ))
}

/// What became of a permission request, once it no longer waits.
fn answered_permission(
    request: &PermissionRequest,
    answer: Option<&PermissionAnswer>,
    closed: Option<CloseReason>,
) -> Option<SharedString> {
    match (answer, closed) {
        (Some(PermissionAnswer::Selected(id)), _) => {
            let name = request
                .options
                .iter()
                .find(|option| &option.id == id)
                .map_or(id.as_str(), |option| option.name.as_str());
            Some(
                rust_i18n::t!("session.request.chose", option = name)
                    .into_owned()
                    .into(),
            )
        }
        (Some(PermissionAnswer::Cancelled), _) => Some(text("session.request.cancelled")),
        (None, Some(reason)) => Some(closed_reason(reason)),
        (None, None) => None,
    }
}

/// What became of a question, once it no longer waits.
fn answered_question(answer: Option<&QuestionAnswer>, closed: Option<CloseReason>) -> Option<SharedString> {
    match (answer, closed) {
        (Some(QuestionAnswer::Accept(_)), _) => Some(text("session.request.sent")),
        (Some(QuestionAnswer::Decline), _) => Some(text("session.request.declined")),
        (Some(QuestionAnswer::Cancel), _) => Some(text("session.request.dismissed")),
        (None, Some(reason)) => Some(closed_reason(reason)),
        (None, None) => None,
    }
}

fn closed_reason(reason: CloseReason) -> SharedString {
    text(match reason {
        CloseReason::Answered => "session.request.answered",
        CloseReason::TurnCancelled => "session.request.turn_cancelled",
        CloseReason::Withdrawn => "session.request.withdrawn",
        CloseReason::Stopped => "session.request.stopped",
        CloseReason::Refused => "session.request.refused",
    })
}

fn question_labels() -> QuestionLabels {
    QuestionLabels {
        submit: text("session.question.submit"),
        decline: text("session.question.decline"),
        dismiss: text("session.question.dismiss"),
        required: text("session.question.required"),
        unknown: text("session.question.unknown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gargouille_model::Timestamp;

    fn entry(seq: i64, entry: Entry) -> TranscriptEntry {
        TranscriptEntry {
            seq,
            at: Timestamp(0),
            updated_at: Timestamp(0),
            entry,
            body_bytes: None,
        }
    }

    /// A lead of the brief's card `brief` alone.
    fn briefed(brief: Option<BriefCard>) -> Lead {
        Lead {
            events: Vec::new(),
            brief,
        }
    }

    fn happened(minute: i64, said: &str) -> EventShown {
        EventShown {
            at: Timestamp(minute * 60_000),
            icon: IconName::Eye,
            text: said.to_owned().into(),
            by_me: false,
            what: gargouille_model::Happened::ForcePushed,
        }
    }

    /// The user's approval, as its source tells it at `minute`.
    fn approval(minute: i64) -> EventShown {
        EventShown {
            by_me: true,
            what: gargouille_model::Happened::Reviewed {
                verdict: gargouille_model::ReviewState::Approved,
            },
            ..happened(minute, "You approved")
        }
    }

    #[test]
    fn what_the_conversation_tells_the_user_did_is_not_told_again_before_the_brief() {
        let home = ItemKey::change("github", "github.com", "acme/widget", 12);
        let approved = |seq, minute: i64, item: &ItemKey| TranscriptEntry {
            at: Timestamp(minute * 60_000),
            ..entry(
                seq,
                Entry::ItemEvent(gargouille_model::ItemEvent {
                    item: item.clone(),
                    action: UserAction::Approved,
                }),
            )
        };
        let asked = happened(1, "ada requested your review");
        let lead = Lead {
            events: vec![asked.clone(), approval(2), approval(40)],
            brief: None,
        };
        // Approved in Gargouille at 41: the source's approval at 40 is that one, told among the
        // turns; the one at 2 was given elsewhere and stays.
        let told = untold(lead.clone(), &[approved(1, 41, &home)], Some(&home));
        assert_eq!(told.events, [asked.clone(), approval(2)]);
        // On another item, or someone else's approval: nothing is left out.
        let other = ItemKey::change("github", "github.com", "acme/widget", 13);
        assert_eq!(untold(lead.clone(), &[approved(1, 41, &other)], Some(&home)), lead);
        let theirs = Lead {
            events: vec![EventShown {
                by_me: false,
                ..approval(40)
            }],
            brief: None,
        };
        assert_eq!(untold(theirs.clone(), &[approved(1, 41, &home)], Some(&home)), theirs);
        // Each act told is one event of the source's: two approvals here leave none.
        let twice = untold(lead, &[approved(1, 41, &home), approved(2, 3, &home)], Some(&home));
        assert_eq!(twice.events, [asked]);
    }

    #[test]
    fn the_items_events_lead_before_its_brief_in_their_order() {
        let entries = [message(4, MessageRole::User, "hi")];
        let events = vec![happened(1, "ada requested your review"), happened(2, "You approved")];
        let brief = Some(BriefCard::Pending);
        let led = lead(
            rows(&entries, true, false, false, &HashMap::new(), &|_| None),
            Lead {
                events: events.clone(),
                brief,
            },
        );
        assert!(matches!(led[0], ConvRow::Earlier { .. }));
        assert_eq!(led[1], ConvRow::Happened(0, events[0].clone()));
        assert_eq!(led[2], ConvRow::Happened(1, events[1].clone()));
        assert_eq!(led[3], ConvRow::Brief(BriefCard::Pending));
        assert!(matches!(led[4], ConvRow::User { seq: 4, .. }));
        assert_eq!(
            led_by(&led),
            Lead {
                events: events.clone(),
                brief
            }
        );
        // Without a brief, the events alone lead.
        let alone = lead(
            rows(&entries, false, false, false, &HashMap::new(), &|_| None),
            Lead {
                events: events.clone(),
                brief: None,
            },
        );
        assert_eq!(alone.len(), 3);
        assert_eq!(led_by(&alone).events, events);
        // A new event comes after the others: only it is added.
        let mut more = events.clone();
        more.push(happened(3, "ada pushed 1 commit"));
        let next = lead(
            rows(&entries, true, false, false, &HashMap::new(), &|_| None),
            Lead { events: more, brief },
        );
        assert_eq!(splice(&led, &next), Some((3..3, 1)));
    }

    #[test]
    fn the_brief_leads_the_turns_after_the_earlier_marker() {
        let written = |id, actions| BriefCard::Written { id, actions };
        let entries = [
            message(4, MessageRole::User, "hi"),
            message(5, MessageRole::Agent, "hello"),
        ];
        let led = lead(
            rows(&entries, false, false, false, &HashMap::new(), &|_| None),
            briefed(Some(written(7, 2))),
        );
        assert_eq!(led[0], ConvRow::Brief(written(7, 2)));
        assert_eq!(led.len(), 3);
        assert_eq!(led_by(&led), briefed(Some(written(7, 2))));
        // Earlier entries to read: the marker stays first, at the top.
        let led = lead(
            rows(&entries, true, false, false, &HashMap::new(), &|_| None),
            briefed(Some(written(7, 0))),
        );
        assert!(matches!(led[0], ConvRow::Earlier { .. }));
        assert_eq!(led[1], ConvRow::Brief(written(7, 0)));
        // No brief: the rows as they were.
        let plain = rows(&entries, false, false, false, &HashMap::new(), &|_| None);
        assert_eq!(lead(plain.clone(), Lead::default()), plain);
        assert_eq!(led_by(&plain), Lead::default());
        // A new brief replaces only its row.
        let (old, new) = (
            lead(plain.clone(), briefed(Some(written(7, 0)))),
            lead(plain.clone(), briefed(Some(written(8, 1)))),
        );
        assert_eq!(splice(&old, &new), Some((0..1, 1)));
        // So does the brief written in place of its card being written.
        let (old, new) = (
            lead(plain.clone(), briefed(Some(BriefCard::Pending))),
            lead(plain, briefed(Some(written(8, 1)))),
        );
        assert_eq!(splice(&old, &new), Some((0..1, 1)));
    }

    fn message(seq: i64, role: MessageRole, said: &str) -> TranscriptEntry {
        entry(
            seq,
            Entry::Message {
                role,
                id: None,
                text: said.into(),
                content: Vec::new(),
            },
        )
    }

    /// What the user did on an item is a row of its own, between the turns: it ends the trace
    /// before it.
    #[test]
    fn what_the_user_did_on_an_item_is_a_row_of_its_own() {
        let event = gargouille_model::ItemEvent {
            item: ItemKey::change("github", "github.com", "acme/widget", 12),
            action: UserAction::Approved,
        };
        let entries = [call(1), entry(2, Entry::ItemEvent(event.clone())), call(3)];

        let plain = rows(&entries, false, false, false, &HashMap::new(), &|_| None);

        assert_eq!(plain.len(), 3);
        assert_eq!(
            plain[1],
            ConvRow::Event {
                seq: 2,
                at: Timestamp(0),
                icon: IconName::Check,
                text: "You approved".into(),
            }
        );
        // In a conversation about other items, it is named.
        let named = rows(&entries, false, false, false, &HashMap::new(), &|key: &ItemKey| {
            (*key == event.item).then(|| "acme/widget#12".into())
        });
        assert!(matches!(&named[1], ConvRow::Event { text, .. } if text.as_ref() == "You approved acme/widget#12"));
    }

    /// The item's own conversation says what the user did; another one names the item too.
    #[test]
    fn an_item_event_says_what_the_user_did_and_names_the_item_elsewhere() {
        assert_eq!(event_text(&UserAction::Approved, None), "You approved");
        assert_eq!(
            event_text(&UserAction::Approved, Some("acme/widget#12")),
            "You approved acme/widget#12"
        );
        let merged = UserAction::Merged {
            into: Some("main".into()),
        };
        assert_eq!(event_text(&merged, None), "You merged into main");
        assert_eq!(
            event_text(&merged, Some("acme/widget#12")),
            "You merged acme/widget#12 into main"
        );
        assert_eq!(event_text(&UserAction::Merged { into: None }, None), "You merged");
        let moved = UserAction::Moved { to: "In review".into() };
        assert_eq!(event_text(&moved, Some("ACME-1")), "You moved ACME-1 to In review");
        assert_eq!(event_text(&UserAction::MarkedDone, None), "You marked done");
        assert_eq!(event_icon(&merged), IconName::GitMerge);
    }

    fn call(seq: i64) -> TranscriptEntry {
        entry(
            seq,
            Entry::ToolCall(ToolCall {
                id: format!("call-{seq}"),
                ..ToolCall::default()
            }),
        )
    }

    #[test]
    fn thoughts_and_tool_calls_between_messages_are_one_trace() {
        let entries = [
            message(1, MessageRole::User, "fix it"),
            message(2, MessageRole::Thought, "hmm"),
            call(3),
            call(4),
            message(5, MessageRole::Agent, "done"),
        ];
        let rows = rows(&entries, false, false, false, &HashMap::new(), &|_| None);
        assert_eq!(rows.len(), 3);
        assert!(matches!(&rows[1], ConvRow::Trace { seq: 2, steps, running: false } if steps.len() == 3));
    }

    #[test]
    fn how_it_started_is_under_the_first_message_once_that_one_is_held() {
        let entries = [
            message(1, MessageRole::User, "fix it"),
            message(2, MessageRole::Agent, "done"),
            message(3, MessageRole::User, "thanks"),
        ];
        let rows = |more| rows(&entries, more, false, false, &HashMap::new(), &|_| None);
        let steps = StartSteps::new([gargouille_model::agent::StartAction::Agent]);
        let with = started(rows(false), Some(&steps), false);
        assert_eq!(with.len(), 4);
        assert_eq!(with[1], ConvRow::Started(steps.clone()));
        assert_eq!(
            started(rows(true), Some(&steps), true),
            rows(true),
            "not its first message"
        );
        assert_eq!(started(rows(false), None, false), rows(false));
    }

    #[test]
    fn a_checklist_is_no_row_and_does_not_part_the_steps_around_it_a_document_is_one() {
        let plan = |seq, plan| {
            entry(
                seq,
                Entry::Plan {
                    id: format!("plan-{seq}"),
                    plan,
                },
            )
        };
        let document = Plan::Markdown {
            content: "# Plan".into(),
            path: None,
        };
        let entries = [call(1), plan(2, Plan::Items(Vec::new())), call(3), plan(4, document)];
        let rows = rows(&entries, false, false, false, &HashMap::new(), &|_| None);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(matches!(&rows[0], ConvRow::Trace { seq: 1, steps, .. } if steps.len() == 2));
        assert!(matches!(&rows[1], ConvRow::Plan { seq: 4, content } if content.as_ref() == "# Plan"));
    }

    #[test]
    fn only_the_images_a_call_read_or_edited_are_its() {
        let at = |path: &str| gargouille_model::agent::Location {
            path: path.into(),
            line: None,
        };
        let call = |kind, status| ToolCall {
            kind: Some(kind),
            status: Some(status),
            locations: Some(vec![
                at("/w/a.png"),
                at("/w/lib.rs"),
                at("/w/B.JPG"),
                at("/w/icon.svg"),
                at("/w/a.png"),
            ]),
            ..ToolCall::default()
        };
        let images = |call: &ToolCall| {
            images_of(call)
                .into_iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
        };
        for kind in [ToolKind::Read, ToolKind::Edit] {
            assert_eq!(images(&call(kind, ToolStatus::Completed)), ["/w/a.png", "/w/B.JPG"]);
        }
        for (kind, status) in [
            (ToolKind::Read, ToolStatus::InProgress),
            (ToolKind::Edit, ToolStatus::Failed),
            (ToolKind::Search, ToolStatus::Completed),
            (ToolKind::Delete, ToolStatus::Completed),
        ] {
            assert_eq!(images(&call(kind, status)), [""; 0], "{kind:?}, {status:?}");
        }
    }

    #[test]
    fn an_item_embedded_with_its_link_is_its_chip_and_a_file_embedded_is_an_attachment() {
        let page = "https://example.com/acme/widget/pull/1";
        let resource = |uri: &str| PromptBlock::Resource {
            uri: uri.into(),
            mime_type: Some("text/markdown".into()),
            text: true,
            bytes: 10,
        };
        let sent = entry(
            1,
            Entry::Message {
                role: MessageRole::User,
                id: None,
                text: "look".into(),
                content: vec![
                    PromptBlock::Text("look".into()),
                    PromptBlock::ResourceLink {
                        uri: page.into(),
                        name: "acme/widget#1".into(),
                        mime_type: None,
                        title: None,
                        description: None,
                        size: None,
                    },
                    resource(page),
                    resource("file:///notes.md"),
                ],
            },
        );
        let rows = rows(&[sent], false, false, false, &HashMap::new(), &|_| None);
        let ConvRow::User {
            text,
            links,
            attachments,
            ..
        } = &rows[0]
        else {
            panic!("{rows:?}");
        };
        assert_eq!(links.len(), 1);
        assert!(!text.contains(page), "{text}");
        // The file embedded is what the user attached: a chip, not words.
        assert!(!text.contains("notes.md"), "{text}");
        let names: Vec<&str> = attachments.iter().map(|sent| sent.name.as_ref()).collect();
        assert_eq!(names, ["notes.md"]);
    }

    #[test]
    fn review_comments_show_the_files_they_link_as_files_sent_as_links() {
        // What "Send to agent" gives: the comments as text, a link to each file commented on.
        let sent = entry(
            1,
            Entry::Message {
                role: MessageRole::User,
                id: None,
                text: "## Comment 1".into(),
                content: vec![
                    PromptBlock::Text("## Comment 1".into()),
                    PromptBlock::ResourceLink {
                        uri: "file:///work/src/lib.rs".into(),
                        name: "src/lib.rs".into(),
                        mime_type: None,
                        title: None,
                        description: None,
                        size: Some(120),
                    },
                ],
            },
        );
        let rows = rows(&[sent], false, false, false, &HashMap::new(), &|_| None);
        let ConvRow::User { links, attachments, .. } = &rows[0] else {
            panic!("{rows:?}");
        };
        assert!(links.is_empty(), "a file is no item: {links:?}");
        let said: Vec<(&str, &str)> = attachments
            .iter()
            .map(|sent| (sent.name.as_ref(), sent.detail.as_ref()))
            .collect();
        assert_eq!(said, [("src/lib.rs", "RS · 120 B · as a link")]);
    }

    #[test]
    fn a_running_turn_shows_it_works() {
        let entries = [message(1, MessageRole::User, "fix it")];
        let rows_running = rows(&entries, true, false, true, &HashMap::new(), &|_| None);
        assert_eq!(rows_running.first(), Some(&ConvRow::Earlier { loading: false }));
        assert_eq!(rows_running.last(), Some(&ConvRow::Working));
        let entries = [message(1, MessageRole::User, "fix it"), call(2)];
        let rows_running = rows(&entries, false, false, true, &HashMap::new(), &|_| None);
        assert!(matches!(
            rows_running.last(),
            Some(ConvRow::Trace { running: true, .. })
        ));
    }

    #[test]
    fn a_splice_keeps_what_both_start_and_end_with() {
        let a = ConvRow::User {
            seq: 1,
            text: "a".into(),
            links: Vec::new(),
            attachments: Vec::new(),
        };
        let b = ConvRow::Agent {
            seq: 2,
            text: "b".into(),
        };
        let b2 = ConvRow::Agent {
            seq: 2,
            text: "bc".into(),
        };
        let earlier = ConvRow::Earlier { loading: false };
        // Streaming: the last row grows.
        assert_eq!(
            splice(&[a.clone(), b.clone()], &[a.clone(), b2.clone()]),
            Some((1..2, 1))
        );
        // Paging: rows come before, after the marker.
        assert_eq!(
            splice(&[earlier.clone(), b.clone()], &[earlier.clone(), a.clone(), b.clone()]),
            Some((1..1, 1))
        );
        let same = std::slice::from_ref(&a);
        assert_eq!(splice(same, same), None);
    }

    #[test]
    fn earlier_rows_keep_the_readers_place_past_the_brief() {
        let user = |seq| ConvRow::User {
            seq,
            text: "a".into(),
            links: Vec::new(),
            attachments: Vec::new(),
        };
        let brief = Lead {
            events: vec![happened(1, "ada requested your review")],
            brief: Some(BriefCard::Written { id: 7, actions: 1 }),
        };
        let old = lead(
            vec![ConvRow::Earlier { loading: false }, user(10), user(11)],
            brief.clone(),
        );
        let at = |item_ix, offset: f32| ListOffset {
            item_ix,
            offset_in_item: Pixels::from(offset),
        };
        // More to load still, then none: either way the reader stays on the first message held.
        let more = lead(
            vec![
                ConvRow::Earlier { loading: false },
                user(1),
                user(2),
                user(10),
                user(11),
            ],
            brief.clone(),
        );
        assert_eq!(kept_place(&old, &more, at(0, 4.)), Some(at(5, 0.)), "from the marker");
        assert_eq!(kept_place(&old, &more, at(1, 4.)), Some(at(5, 0.)), "from an event");
        assert_eq!(kept_place(&old, &more, at(2, 4.)), Some(at(5, 0.)), "from the brief");
        let all = lead(vec![user(1), user(2), user(10), user(11)], brief);
        assert_eq!(kept_place(&old, &all, at(0, 4.)), Some(at(4, 0.)));
        assert_eq!(
            kept_place(&old, &all, at(3, 7.)),
            Some(at(4, 7.)),
            "on a message: as far in"
        );
    }

    #[test]
    fn earlier_rows_keep_the_readers_place() {
        let user = |seq| ConvRow::User {
            seq,
            text: "a".into(),
            links: Vec::new(),
            attachments: Vec::new(),
        };
        let earlier = ConvRow::Earlier { loading: false };
        let old = [earlier.clone(), user(10), user(11)];
        let new = [earlier, user(1), user(2), user(10), user(11)];
        let at = |item_ix, offset: f32| ListOffset {
            item_ix,
            offset_in_item: Pixels::from(offset),
        };
        // On the marker: the first row held, at the top.
        assert_eq!(kept_place(&old, &new, at(0, 4.)), Some(at(3, 0.)));
        // On a row: the same row, as far into it.
        assert_eq!(kept_place(&old, &new, at(2, 7.)), Some(at(4, 7.)));
        // A row no longer there: the next one, from its top.
        let changed = [ConvRow::Earlier { loading: false }, user(1), user(11)];
        assert_eq!(kept_place(&old, &changed, at(1, 7.)), Some(at(2, 0.)));
    }
}
