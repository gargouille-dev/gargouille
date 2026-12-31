//! Sessions with coding agents and their transcripts (user data, `sql/user/0003.sql`).
//!
//! A session's updates are folded into its transcript as they arrive ([`Writer::apply_update`]):
//! a message chunk grows its message (the last message of its role and id: ACP starts a new
//! message when the id changes; without ids, a chunk continues the transcript's last entry only),
//! a tool call, a plan and a compaction are one entry each, patched or replaced, a permission
//! request or a question one entry with its answer and how it closed. Config options, commands and
//! usage keep their latest value only. A change of an entry touches [`Entity::Transcript`] (from
//! the first entry changed: [`Change::from_seq`](crate::Change::from_seq)) and
//! [`Entity::Session`] (lists sort by `updated_at`); a change of the session's row only the
//! latter. The session's row follows its entries once per transaction, however many changed.
//!
//! A tool call's body (its content and raw input, possibly large) is kept apart: a patch that
//! does not change it leaves it, and windows of a transcript ([`Reader::transcript_window`]) read
//! tool calls without it ([`Reader::tool_call_content`] reads it). A permission request keeps its
//! tool call's id and only what it asked beyond the tool call's entry, joined back when read.
//!
//! The user's prompt is a message; one of more than one text block also keeps its blocks
//! (`sql/user/0004.sql`): images, audio and embedded resources described without their payload,
//! which is stored apart, once per content (SHA-256), and read block by block
//! ([`Reader::prompt_content`]), never with a transcript.
//!
//! A sub-agent's session (`sql/user/0005.sql`) is a session with a parent, created by its first
//! announcement ([`Writer::announce_subagent`]) and patched by the next ones: never moved to
//! another parent, never one of another tree's (an announcement naming a session stored without
//! this parent is refused). Lists show sessions without a parent ([`Reader::sessions`]); a
//! session's children are listed apart ([`Reader::subagents`]) and deleted with it. A sub-agent's
//! status is its root's; what it may do and its work state are forgotten (state unknown, nothing
//! allowed) when its root is resumed, detached or closed ([`Writer::forget_subagent_activity`]).
//! A message to or from another session is one entry, patched by id, its chunks appended.
//!
//! Background work (`sql/user/0006.sql`, ACP v2): a session keeps the latest list its agent gave
//! (`sessions.background`; NULL when not reported, or forgotten with its activity, never "nothing
//! runs"), a tool call its capabilities, and each terminal is one entry, patched, its output kept
//! apart (`session_terminal_output`) and bounded: its last [`TERMINAL_OUTPUT_KEPT`] bytes, the
//! oldest dropped (the entry counts both), read on demand ([`Reader::terminal_output`]), never
//! with a transcript or a window. Bytes appended are written as one piece per write; a snapshot
//! replaces them all.
//!
//! Updates about a session that is no longer stored (deleted meanwhile) are dropped.

use std::path::{Path, PathBuf};

use gargouille_model::agent::{
    BackgroundWork, CloseReason, Command, CompactionStatus, ConfigOption, Cost, Entry, Location, MAX_BLOCK_BYTES,
    MAX_PROMPT_BYTES, MessageRole, Patch, PermissionAnswer, PermissionCommand, PermissionOption, PermissionRequest,
    Plan, PlanEntry, PlanStatus, PromptBlock, PromptContent, Question, QuestionAnswer, RequestAnswer, RequestId,
    ResourceBody, SessionAbout, SessionContent, SessionId, SessionKey, SessionMessage, SessionState, SessionStatus,
    SessionSummary, StartSteps, Subagent, SubagentCapabilities, SubagentProgress, SubagentState, SubagentUpdate,
    SummaryContent, SystemPromptSent, Terminal, TerminalCapabilities, TerminalUpdate, ToolCall, ToolCallContent,
    ToolCapabilities, ToolContent, ToolKind, ToolStatus, Transcript, TranscriptEntry, Update, Usage, Window,
};
use gargouille_model::{ItemEvent, ItemKey, Timestamp};
use rusqlite::{Connection, OptionalExtension as _, Row, params};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use crate::read::parse;
use crate::{Entity, Error, Reader, Result, Writer};

/// How many bytes of a terminal's output are kept: its last ones. A process writing more (a dev
/// server running for hours) has its oldest bytes dropped.
pub const TERMINAL_OUTPUT_KEPT: usize = 256 * 1024;

/// What the user did on an item, not told to the session's agent yet
/// ([`Reader::item_events_to_tell`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntoldEvent {
    /// Its place in the transcript: [`Writer::mark_item_events_told`] marks it told, with those
    /// before.
    pub seq: i64,
    /// When the user did it.
    pub at: Timestamp,
    /// What they did.
    pub event: ItemEvent,
}

/// A session to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSession<'a> {
    /// Its agent's id in `agents.toml`.
    pub agent: &'a str,
    /// The agent's id for it.
    pub agent_session: &'a SessionId,
    /// Its folder, absolute.
    pub folder: &'a Path,
    /// The directories the agent may work in besides the folder, absolute, in order.
    pub additional_directories: &'a [PathBuf],
    /// What it is about.
    pub about: Option<&'a SessionAbout>,
    /// The agent's title for it, when known (an imported session).
    pub agent_title: Option<&'a str>,
    /// The system prompt it starts with.
    pub system_prompt: Option<&'a str>,
    /// How the system prompt reached the agent, when it already did.
    pub system_prompt_sent: Option<SystemPromptSent>,
    /// Whether an agent is attached.
    pub status: SessionStatus,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it was last active (`created_at` for a new one).
    pub updated_at: Timestamp,
    /// Started by its first message, not kept yet by its starter: not listed until
    /// [`Writer::kept`].
    pub starting: bool,
}

/// What lists show of a session (not its system prompt, nor its latest config options).
macro_rules! summary_columns {
    () => {
        "id, agent, agent_session, folder, additional_directories, about_kind, about, title, agent_title, created_at,
         updated_at, last_message_at, done_at, unread, system_prompt_sent, status, parent, subagent_title,
         subagent_description, subagent_cancel, subagent_state, background,
         (SELECT group_concat(ifnull(position, '') || char(9) || item, char(10)) FROM session_links
          WHERE session = sessions.id AND state = 'linked')"
    };
}

/// An entry, its tool call body's size, and (whole reads only) the body.
macro_rules! entry_columns {
    () => {
        "e.seq, e.kind, e.ref, e.role, e.text, e.content, e.at, e.updated_at, b.bytes"
    };
}

/// The queries sessions run most, named so that tests check their plans: each searches an index,
/// none sorts.
pub(crate) mod sql {
    /// Every session without a parent, most recently changed first; not one still starting.
    pub(crate) const SESSIONS: &str = concat!(
        "SELECT ",
        summary_columns!(),
        " FROM sessions WHERE parent IS NULL AND starting = 0 ORDER BY updated_at DESC, id DESC"
    );
    /// A session's children, in the order they were announced.
    pub(crate) const SUBAGENTS: &str = concat!(
        "SELECT ",
        summary_columns!(),
        " FROM sessions WHERE parent = ?1 ORDER BY id"
    );
    /// The session at the top of a session's tree: itself, for one without a parent.
    pub(crate) const ROOT: &str = "WITH RECURSIVE up (id, parent) AS (
           SELECT id, parent FROM sessions WHERE id = ?1
           UNION SELECT s.id, s.parent FROM sessions s JOIN up ON s.id = up.parent)
         SELECT id FROM up WHERE parent IS NULL";
    /// The child a session announced, by the agent's id for it.
    pub(crate) const CHILD: &str = "SELECT id, parent FROM sessions WHERE agent = ?1 AND agent_session = ?2";
    /// Every descendant of a session: its children, theirs…
    pub(crate) const DESCENDANTS: &str = "WITH RECURSIVE down (id) AS (
           SELECT id FROM sessions WHERE parent = ?1
           UNION SELECT s.id FROM sessions s JOIN down ON s.parent = down.id)
         SELECT id FROM down";
    /// One session.
    pub(crate) const SESSION: &str = concat!("SELECT ", summary_columns!(), " FROM sessions WHERE id = ?1");
    /// One session's system prompt, while it is still to be sent with a prompt.
    pub(crate) const PENDING_SYSTEM_PROMPT: &str =
        "SELECT system_prompt FROM sessions WHERE id = ?1 AND system_prompt_sent IS NULL";
    /// One session with its system prompt and the latest its agent told: what a transcript has
    /// besides its entries.
    pub(crate) const TRANSCRIPT_SESSION: &str = concat!(
        "SELECT ",
        summary_columns!(),
        ", system_prompt, config_options, commands, usage_used, usage_size, cost_amount, cost_currency,
          start_steps
         FROM sessions WHERE id = ?1"
    );
    /// The latest entry of a kind named `ref`: a tool call, a plan, a compaction, a request.
    pub(crate) const LATEST: &str =
        "SELECT seq, content FROM session_entries WHERE session = ?1 AND kind = ?2 AND ref = ?3
         ORDER BY seq DESC LIMIT 1";
    /// The session's last message, whatever came since.
    pub(crate) const LAST_MESSAGE: &str =
        "SELECT seq, role, ref FROM session_entries WHERE session = ?1 AND kind = 'message'
         ORDER BY seq DESC LIMIT 1";
    /// The session's plans, the last begun first: one an id, so a few.
    pub(crate) const PLANS: &str = "SELECT content, updated_at FROM session_entries
         WHERE session = ?1 AND kind = 'plan' ORDER BY seq DESC";
    /// When the user last wrote in the session.
    pub(crate) const LAST_PROMPT: &str = "SELECT at FROM session_entries
         WHERE session = ?1 AND kind = 'message' AND role = 'user' ORDER BY seq DESC LIMIT 1";
    /// The session's latest message with this id and role.
    pub(crate) const MESSAGE: &str = "SELECT seq FROM session_entries
         WHERE session = ?1 AND kind = 'message' AND ref = ?2 AND role = ?3 ORDER BY seq DESC LIMIT 1";
    /// The session's last entry.
    pub(crate) const LAST_ENTRY: &str =
        "SELECT seq, role, ref, kind FROM session_entries WHERE session = ?1 ORDER BY seq DESC LIMIT 1";
    /// The sessions without a parent about an item, in order.
    pub(crate) const ABOUT: &str =
        "SELECT id FROM sessions WHERE about = ?1 AND about_kind = 'item' AND parent IS NULL ORDER BY id";
    /// The sessions without a parent linking an item, in order.
    pub(crate) const LINKING: &str = "SELECT l.session FROM session_links l JOIN sessions s ON s.id = l.session
         WHERE l.item = ?1 AND l.state = 'linked' AND s.parent IS NULL ORDER BY l.session";
    /// What the user did on items that no prompt the agent took told yet, in a session, in order.
    /// Only an item event has `told` (0 until told): NULL for any other entry.
    pub(crate) const EVENTS_TO_TELL: &str =
        "SELECT seq, at, content FROM session_entries WHERE session = ?1 AND told = 0 ORDER BY seq";
    /// Requests still waiting, in every session.
    pub(crate) const WAITING: &str = "SELECT session, seq, content FROM session_entries WHERE waiting = 1";
    /// A tool call's body.
    pub(crate) const TOOL_BODY: &str =
        "SELECT content, raw_input FROM session_tool_bodies WHERE session = ?1 AND seq = ?2";
    /// A payload of a prompt's block, by its SHA-256.
    pub(crate) const PAYLOAD_BY_HASH: &str = "SELECT id FROM prompt_payloads WHERE hash = ?1";
    /// The blocks of the prompts from entry `?2` to entry `?3`, in order, without their payload.
    pub(crate) const PROMPT_BLOCKS: &str =
        "SELECT seq, kind, text, uri, name, title, description, mime_type, size, resource, bytes
         FROM session_prompt_blocks WHERE session = ?1 AND seq BETWEEN ?2 AND ?3 ORDER BY seq, idx";
    /// One block of a prompt, with its payload.
    pub(crate) const PROMPT_CONTENT: &str =
        "SELECT b.kind, b.text, b.uri, b.name, b.title, b.description, b.mime_type, b.size, b.resource, p.data
         FROM session_prompt_blocks b LEFT JOIN prompt_payloads p ON p.id = b.payload
         WHERE b.session = ?1 AND b.seq = ?2 AND b.idx = ?3";
    /// Every entry, whole.
    pub(crate) const ENTRIES: &str = concat!(
        "SELECT ",
        entry_columns!(),
        ", b.content, b.raw_input FROM session_entries e
         LEFT JOIN session_tool_bodies b ON b.session = e.session AND b.seq = e.seq
         WHERE e.session = ?1 ORDER BY e.seq"
    );
    /// The last `?2` entries, last first, without bodies.
    pub(crate) const ENTRIES_LAST: &str = concat!(
        "SELECT ",
        entry_columns!(),
        ", NULL, NULL FROM session_entries e
         LEFT JOIN session_tool_bodies b ON b.session = e.session AND b.seq = e.seq
         WHERE e.session = ?1 ORDER BY e.seq DESC LIMIT ?2"
    );
    /// A terminal's output kept, in order.
    pub(crate) const TERMINAL_OUTPUT: &str =
        "SELECT data FROM session_terminal_output WHERE session = ?1 AND seq = ?2 ORDER BY idx";
    /// A terminal's pieces of output, oldest first, with their sizes (not their bytes).
    pub(crate) const TERMINAL_OUTPUT_ROWS: &str =
        "SELECT idx, length(data) FROM session_terminal_output WHERE session = ?1 AND seq = ?2 ORDER BY idx";
    /// The place of a terminal's next piece of output.
    pub(crate) const TERMINAL_OUTPUT_NEXT: &str =
        "SELECT coalesce(max(idx) + 1, 0) FROM session_terminal_output WHERE session = ?1 AND seq = ?2";
    /// The `?3` entries before `?2`, last first, without bodies.
    pub(crate) const ENTRIES_BEFORE: &str = concat!(
        "SELECT ",
        entry_columns!(),
        ", NULL, NULL FROM session_entries e
         LEFT JOIN session_tool_bodies b ON b.session = e.session AND b.seq = e.seq
         WHERE e.session = ?1 AND e.seq < ?2 ORDER BY e.seq DESC LIMIT ?3"
    );
    /// The latest entry of kind `?2` with the reference `?3` (a tool call's or a terminal's id),
    /// without its body.
    pub(crate) const ENTRY_BY_REF: &str = concat!(
        "SELECT ",
        entry_columns!(),
        ", NULL, NULL FROM session_entries e
         LEFT JOIN session_tool_bodies b ON b.session = e.session AND b.seq = e.seq
         WHERE e.session = ?1 AND e.kind = ?2 AND e.ref = ?3 ORDER BY e.seq DESC LIMIT 1"
    );
    /// The entries from `?2` on, without bodies.
    pub(crate) const ENTRIES_FROM: &str = concat!(
        "SELECT ",
        entry_columns!(),
        ", NULL, NULL FROM session_entries e
         LEFT JOIN session_tool_bodies b ON b.session = e.session AND b.seq = e.seq
         WHERE e.session = ?1 AND e.seq >= ?2 ORDER BY e.seq"
    );
}

/// What a transaction changes in a session's row because its entries changed: written once, when
/// the transaction ends ([`Writer::finish`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct SessionRow {
    /// The latest change of an entry.
    updated_at: i64,
    /// The latest message said, if any.
    last_message_at: Option<i64>,
}

/// An entry as stored, borrowed from what is folded in: serialized like [`Entry`] (tests read
/// every shape back), without copying what it borrows.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum StoredEntry<'a> {
    ToolCall(StoredCall<'a>),
    Plan {
        id: &'a str,
        plan: &'a Plan,
    },
    Permission {
        request: StoredRequest<'a>,
        answer: Option<&'a PermissionAnswer>,
        closed: Option<CloseReason>,
    },
    Question {
        question: &'a Question,
        answer: Option<&'a QuestionAnswer>,
        closed: Option<CloseReason>,
    },
}

/// A tool call as stored: like [`ToolCall`]; its entry's without the body, a permission's with
/// only what differs from its entry.
#[derive(Serialize)]
struct StoredCall<'a> {
    id: &'a str,
    title: Option<&'a str>,
    kind: Option<ToolKind>,
    status: Option<ToolStatus>,
    content: Option<&'a [ToolContent]>,
    locations: Option<&'a [Location]>,
    raw_input: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capabilities: Option<ToolCapabilities>,
}

/// A permission request as stored: like [`PermissionRequest`].
#[derive(Serialize)]
struct StoredRequest<'a> {
    id: RequestId,
    session: &'a SessionId,
    tool_call: Option<StoredCall<'a>>,
    options: &'a [PermissionOption],
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<&'a PermissionCommand>,
}

/// `asked`, unless `stored` is the same.
fn unless_same<'a, T: PartialEq + ?Sized>(asked: Option<&'a T>, stored: Option<&T>) -> Option<&'a T> {
    asked.filter(|asked| Some(*asked) != stored)
}

/// Whether `entry` is a request still waiting.
fn is_waiting(entry: &Entry) -> bool {
    matches!(
        entry,
        Entry::Permission { closed: None, .. } | Entry::Question { closed: None, .. }
    )
}

fn kind_of(entry: &Entry) -> &'static str {
    match entry {
        Entry::Message { .. } => "message",
        Entry::ToolCall(_) => "tool_call",
        Entry::Plan { .. } => "plan",
        Entry::Permission { .. } => "permission",
        Entry::Question { .. } => "question",
        Entry::Notice { .. } => "notice",
        Entry::Compaction { .. } => "compaction",
        Entry::SessionMessage { .. } => "session_message",
        Entry::Terminal(_) => "terminal",
        Entry::ItemEvent(_) => "item_event",
    }
}

fn role_str(role: MessageRole) -> &'static str {
    match role {
        MessageRole::User => "user",
        MessageRole::Agent => "agent",
        MessageRole::Thought => "thought",
    }
}

fn role_from(text: &str) -> Result<MessageRole> {
    match text {
        "user" => Ok(MessageRole::User),
        "agent" => Ok(MessageRole::Agent),
        "thought" => Ok(MessageRole::Thought),
        other => Err(Error::Corrupt {
            column: "session_entries.role",
            reason: format!("unknown value {other:?}"),
        }),
    }
}

/// `sets` (`column = value`, a value `?` taking the next parameter after the key, `?1`), numbered
/// and joined; the condition that one of them changes a column (a patch repeating what is stored
/// writes nothing); the last parameter's number.
fn numbered(sets: &[&str]) -> (String, String, usize) {
    let mut number = 1;
    let mut numbered = Vec::with_capacity(sets.len());
    let mut changes = Vec::with_capacity(sets.len());
    for set in sets {
        let set = if set.ends_with('?') {
            number += 1;
            format!("{set}{number}")
        } else {
            (*set).to_owned()
        };
        if let Some((column, value)) = set.split_once(" = ") {
            changes.push(format!("{column} IS NOT {value}"));
        }
        numbered.push(set);
    }
    (numbered.join(", "), changes.join(" OR "), number)
}

fn path_text<'p>(path: &'p Path, column: &'static str) -> Result<&'p str> {
    path.to_str().ok_or_else(|| Error::Unstorable {
        column,
        reason: format!("{} is not UTF-8", path.display()),
    })
}

fn to_json<T: serde::Serialize>(value: &T, column: &'static str) -> Result<String> {
    serde_json::to_string(value).map_err(|error| Error::Unstorable {
        column,
        reason: error.to_string(),
    })
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str, column: &'static str) -> Result<T> {
    serde_json::from_str(text).map_err(|error| Error::Corrupt {
        column,
        reason: error.to_string(),
    })
}

/// Why `prompt` may not be stored, if it may not: empty, a block more than [`MAX_BLOCK_BYTES`],
/// or more than [`MAX_PROMPT_BYTES`] in all. Checked before anything is built or written.
fn storable(prompt: &[PromptContent]) -> Result<()> {
    let refused = |reason: String| {
        Err(Error::Unstorable {
            column: "session_prompt_blocks",
            reason,
        })
    };
    if prompt.is_empty() {
        return refused("the prompt is empty".into());
    }
    let mut total = 0usize;
    for (index, block) in prompt.iter().enumerate() {
        let bytes = block.counted_bytes();
        if bytes > MAX_BLOCK_BYTES {
            return refused(format!(
                "block {}: {bytes} bytes, more than {MAX_BLOCK_BYTES}",
                index + 1
            ));
        }
        total += bytes;
    }
    if total > MAX_PROMPT_BYTES {
        return refused(format!("the prompt: {total} bytes, more than {MAX_PROMPT_BYTES}"));
    }
    Ok(())
}

/// `value` as SQLite's integer.
fn sql_int<T: TryInto<i64>>(value: T, column: &'static str) -> Result<i64> {
    value.try_into().map_err(|_| Error::Unstorable {
        column,
        reason: "out of range".into(),
    })
}

/// A prompt's block as stored (`session_prompt_blocks`), its payload not stored yet.
#[derive(Default)]
struct BlockRow<'a> {
    kind: &'static str,
    text: Option<&'a str>,
    uri: Option<&'a str>,
    name: Option<&'a str>,
    title: Option<&'a str>,
    description: Option<&'a str>,
    mime_type: Option<&'a str>,
    size: Option<i64>,
    resource: Option<&'static str>,
    payload: Option<&'a [u8]>,
}

impl Writer<'_> {
    /// Stores a new session; returns its key.
    ///
    /// # Errors
    ///
    /// [`Error::Unstorable`] for a path that is not UTF-8; a statement failing, as when the agent's
    /// session is already stored.
    pub fn create_session(&mut self, session: &NewSession<'_>) -> Result<SessionKey> {
        let directories = session
            .additional_directories
            .iter()
            .map(|path| path_text(path, "sessions.additional_directories"))
            .collect::<Result<Vec<_>>>()?;
        let (about_kind, about) = match session.about {
            Some(SessionAbout::Item(key)) => (Some("item"), Some(key.to_string())),
            None => (None, None),
        };
        let system_prompt = session.system_prompt.filter(|prompt| !prompt.trim().is_empty());
        self.transaction.execute(
            "INSERT INTO sessions (agent, agent_session, folder, additional_directories, about_kind, about, agent_title,
                                   created_at, updated_at, system_prompt, system_prompt_sent, status, rev, starting)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                session.agent,
                session.agent_session.0,
                path_text(session.folder, "sessions.folder")?,
                to_json(&directories, "sessions.additional_directories")?,
                about_kind,
                about,
                session.agent_title,
                session.created_at.0,
                session.updated_at.0,
                system_prompt,
                system_prompt.and(session.system_prompt_sent).map(SystemPromptSent::as_str),
                session.status.as_str(),
                self.revision.0,
                session.starting,
            ],
        )?;
        let key = SessionKey(self.transaction.last_insert_rowid());
        self.touch(Entity::Session, key.0.to_string());
        Ok(key)
    }

    /// Session `key` works in a folder Gargouille made for it
    /// ([`Workplace::NewFolderIn`](gargouille_model::agent::Workplace::NewFolderIn)): removed
    /// with it while still empty.
    ///
    /// # Errors
    ///
    /// When the statement fails.
    pub fn set_session_owns_folder(&mut self, key: SessionKey) -> Result<()> {
        self.transaction
            .execute("UPDATE sessions SET own_folder = 1 WHERE id = ?1", [key.0])?;
        Ok(())
    }

    /// Keeps how session `key`'s first message started it, `steps`.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn set_session_start(&mut self, key: SessionKey, steps: &StartSteps) -> Result<()> {
        let steps = to_json(steps, "sessions.start_steps")?;
        self.update_session(key, "start_steps = ?2", "start_steps IS NOT ?2", &[&steps])?;
        Ok(())
    }

    /// Updates columns of session `key` with `set` (SQL, `?1` is the key, then `values`), when it
    /// changes something; touches the session then. Returns whether the session is stored.
    fn update_session(
        &mut self,
        key: SessionKey,
        set: &str,
        when: &str,
        values: &[&dyn rusqlite::ToSql],
    ) -> Result<bool> {
        if !self.has_session(key)? {
            return Ok(false);
        }
        let revision = self.revision.0;
        let mut all: Vec<&dyn rusqlite::ToSql> = vec![&key.0];
        all.extend_from_slice(values);
        all.push(&revision);
        let changed = self.transaction.execute(
            &format!(
                "UPDATE sessions SET {set}, rev = ?{} WHERE id = ?1 AND ({when})",
                all.len()
            ),
            all.as_slice(),
        )?;
        if changed > 0 {
            self.touch(Entity::Session, key.0.to_string());
        }
        Ok(true)
    }

    /// The stored session of `agent` the agent names `agent_session`, if any.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn session_by_agent(&self, agent: &str, agent_session: &SessionId) -> Result<Option<SessionKey>> {
        Ok(self
            .transaction
            .query_row(
                "SELECT id FROM sessions WHERE agent = ?1 AND agent_session = ?2",
                params![agent, agent_session.0],
                |row| row.get(0).map(SessionKey),
            )
            .optional()?)
    }

    fn has_session(&self, key: SessionKey) -> Result<bool> {
        Ok(self
            .transaction
            .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1")?
            .query_row([key.0], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// The user's title for session `key`; `None` or blank goes back to the agent's. Returns
    /// whether the session is stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn rename_session(&mut self, key: SessionKey, title: Option<&str>, now: Timestamp) -> Result<bool> {
        let title = title.map(str::trim).filter(|title| !title.is_empty());
        self.update_session(key, "title = ?2, updated_at = ?3", "title IS NOT ?2", &[&title, &now.0])
    }

    /// Marks session `key` done, or not. Returns whether the session is stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn set_session_done(&mut self, key: SessionKey, done: bool, now: Timestamp) -> Result<bool> {
        if done {
            self.update_session(key, "done_at = ?2", "done_at IS NULL", &[&now.0])
        } else {
            self.update_session(key, "done_at = NULL", "done_at IS NOT NULL", &[])
        }
    }

    /// Marks session `key` unread, or read. Returns whether the session is stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn set_session_unread(&mut self, key: SessionKey, unread: bool) -> Result<bool> {
        self.update_session(key, "unread = ?2", "unread IS NOT ?2", &[&unread])
    }

    /// Sets whether an agent is attached to session `key`. Returns whether the session is stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn set_session_status(&mut self, key: SessionKey, status: SessionStatus, now: Timestamp) -> Result<bool> {
        let stored = self.update_session(
            key,
            "status = ?2, updated_at = ?3",
            "status IS NOT ?2",
            &[&status.as_str(), &now.0],
        )?;
        // Its sub-agents run in its agent: theirs is its.
        if stored {
            let changed: Vec<i64> = self
                .transaction
                .prepare_cached(
                    "WITH RECURSIVE down (id) AS (
                       SELECT id FROM sessions WHERE parent = ?1
                       UNION SELECT s.id FROM sessions s JOIN down ON s.parent = down.id)
                     UPDATE sessions SET status = ?2, rev = ?3 WHERE id IN down AND status IS NOT ?2 RETURNING id",
                )?
                .query_map(params![key.0, status.as_str(), self.revision.0], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in changed {
                self.touch(Entity::Session, id.to_string());
            }
        }
        Ok(stored)
    }

    /// What session `key`'s sub-agents (all its descendants) may do and what their work does is
    /// no longer known: its agent is resumed, detached or closed. Their state becomes
    /// [`SubagentState::Unknown`] and nothing is allowed, until their parent tells again; what
    /// the session and its descendants run in the background is not known either (NULL), until
    /// their agent lists it again.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn forget_subagent_activity(&mut self, key: SessionKey) -> Result<()> {
        let unknown = to_json(&SubagentState::Unknown, "sessions.subagent_state")?;
        let changed: Vec<i64> = self
            .transaction
            .prepare_cached(
                "WITH RECURSIVE down (id) AS (
                   SELECT id FROM sessions WHERE parent = ?1
                   UNION SELECT s.id FROM sessions s JOIN down ON s.parent = down.id)
                 UPDATE sessions SET subagent_state = ?2, subagent_cancel = 0, rev = ?3
                 WHERE id IN down AND (subagent_state IS NOT ?2 OR subagent_cancel IS NOT 0) RETURNING id",
            )?
            .query_map(params![key.0, unknown, self.revision.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in changed {
            self.touch(Entity::Session, id.to_string());
        }
        // What the tree runs in the background: not known either (the agent lists it again).
        let forgotten: Vec<i64> = self
            .transaction
            .prepare_cached(
                "WITH RECURSIVE down (id) AS (
                   SELECT ?1
                   UNION SELECT s.id FROM sessions s JOIN down ON s.parent = down.id)
                 UPDATE sessions SET background = NULL, rev = ?2
                 WHERE id IN down AND background IS NOT NULL RETURNING id",
            )?
            .query_map(params![key.0, self.revision.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in forgotten {
            self.touch(Entity::Session, id.to_string());
            self.touch(Entity::Transcript, id.to_string());
        }
        Ok(())
    }

    /// Session `parent` announces a child, or patches what it says about one (`update`, see
    /// [`SubagentUpdate`]): the child's session, created the first time with `parent` as its
    /// parent (for good), its agent's, its status, and (unless told) its folder and directories.
    /// `None` when it is refused: `parent` is not stored, or the agent's id for the child names a
    /// session stored without this parent (another's child, or one of its own).
    ///
    /// # Errors
    ///
    /// [`Error::Unstorable`] for a path that is not UTF-8; when a statement fails.
    pub fn announce_subagent(
        &mut self,
        parent: SessionKey,
        update: &SubagentUpdate,
        now: Timestamp,
    ) -> Result<Option<SessionKey>> {
        let Some((agent, folder, directories, status)) = self
            .transaction
            .prepare_cached("SELECT agent, folder, additional_directories, status FROM sessions WHERE id = ?1")?
            .query_row([parent.0], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .optional()?
        else {
            return Ok(None);
        };
        let known: Option<(i64, Option<i64>)> = self
            .transaction
            .prepare_cached(sql::CHILD)?
            .query_row(params![agent, update.child.0], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        match known {
            Some((child, Some(of))) if of == parent.0 => {
                let child = SessionKey(child);
                self.patch_subagent(child, update, now)?;
                return Ok(Some(child));
            }
            Some(_) => return Ok(None),
            None => {}
        }
        let cwd = match &update.cwd {
            Patch::Set(cwd) => Some(path_text(cwd, "sessions.subagent_cwd")?),
            _ => None,
        };
        let told_directories = match &update.additional_directories {
            Patch::Set(directories) => Some(directories_json(directories)?),
            _ => None,
        };
        let state = match &update.state {
            Patch::Set(state) => Some(to_json(state, "sessions.subagent_state")?),
            _ => None,
        };
        let cancel = matches!(&update.capabilities, Patch::Set(capabilities) if capabilities.cancel);
        self.transaction
            .prepare_cached(
                "INSERT INTO sessions (agent, agent_session, folder, additional_directories, created_at, updated_at,
                                       status, rev, parent, subagent_title, subagent_description, subagent_cwd,
                                       subagent_directories, subagent_cancel, subagent_state, unread)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?
            .execute(params![
                agent,
                update.child.0,
                cwd.unwrap_or(&folder),
                told_directories.as_deref().unwrap_or(&directories),
                now.0,
                status,
                self.revision.0,
                parent.0,
                patch_value(&update.title),
                patch_value(&update.description),
                cwd,
                told_directories,
                cancel,
                state,
                matches!(&update.state, Patch::Set(state) if state.failed()),
            ])?;
        let key = SessionKey(self.transaction.last_insert_rowid());
        self.touch(Entity::Session, key.0.to_string());
        Ok(Some(key))
    }

    /// Patches what child `child`'s parent says about it; its descendants that inherit its folder
    /// or directories follow them.
    fn patch_subagent(&mut self, child: SessionKey, update: &SubagentUpdate, now: Timestamp) -> Result<()> {
        let mut sets: Vec<&str> = Vec::new();
        let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let mut set = |sets: &mut Vec<&str>, column: &'static str, value: Option<Box<dyn rusqlite::ToSql>>| {
            sets.push(column);
            if let Some(value) = value {
                values.push(value);
            }
        };
        match &update.title {
            Patch::Set(title) => set(&mut sets, "subagent_title = ?", Some(Box::new(title.clone()))),
            Patch::Cleared => set(&mut sets, "subagent_title = NULL", None),
            Patch::Unchanged => {}
        }
        match &update.description {
            Patch::Set(description) => set(
                &mut sets,
                "subagent_description = ?",
                Some(Box::new(description.clone())),
            ),
            Patch::Cleared => set(&mut sets, "subagent_description = NULL", None),
            Patch::Unchanged => {}
        }
        match &update.cwd {
            Patch::Set(cwd) => {
                let cwd = path_text(cwd, "sessions.subagent_cwd")?.to_owned();
                set(&mut sets, "subagent_cwd = ?", Some(Box::new(cwd.clone())));
                set(&mut sets, "folder = ?", Some(Box::new(cwd)));
            }
            Patch::Cleared => {
                set(&mut sets, "subagent_cwd = NULL", None);
                set(
                    &mut sets,
                    "folder = (SELECT p.folder FROM sessions p WHERE p.id = sessions.parent)",
                    None,
                );
            }
            Patch::Unchanged => {}
        }
        match &update.additional_directories {
            Patch::Set(directories) => {
                let directories = directories_json(directories)?;
                set(
                    &mut sets,
                    "subagent_directories = ?",
                    Some(Box::new(directories.clone())),
                );
                set(&mut sets, "additional_directories = ?", Some(Box::new(directories)));
            }
            Patch::Cleared => {
                set(&mut sets, "subagent_directories = NULL", None);
                set(
                    &mut sets,
                    "additional_directories = (SELECT p.additional_directories FROM sessions p WHERE p.id = sessions.parent)",
                    None,
                );
            }
            Patch::Unchanged => {}
        }
        match &update.capabilities {
            Patch::Set(capabilities) => set(&mut sets, "subagent_cancel = ?", Some(Box::new(capabilities.cancel))),
            Patch::Cleared => set(&mut sets, "subagent_cancel = 0", None),
            Patch::Unchanged => {}
        }
        match &update.state {
            Patch::Set(state) => {
                let state_text = to_json(state, "sessions.subagent_state")?;
                // It just failed: to be seen. Told again, the user may have seen it already.
                if state.failed() && self.subagent_state(child)?.as_deref() != Some(state_text.as_str()) {
                    set(&mut sets, "unread = 1", None);
                }
                set(&mut sets, "subagent_state = ?", Some(Box::new(state_text)));
            }
            Patch::Cleared => set(&mut sets, "subagent_state = NULL", None),
            Patch::Unchanged => {}
        }
        if sets.is_empty() {
            return Ok(());
        }
        let (sets, when, number) = numbered(&sets);
        values.push(Box::new(now.0));
        let set = format!("{sets}, updated_at = max(updated_at, ?{})", number + 1);
        let values: Vec<&dyn rusqlite::ToSql> = values.iter().map(AsRef::as_ref).collect();
        self.update_session(child, &set, &when, &values)?;
        if !matches!(update.cwd, Patch::Unchanged) {
            self.inherited(child, "folder", "subagent_cwd")?;
        }
        if !matches!(update.additional_directories, Patch::Unchanged) {
            self.inherited(child, "additional_directories", "subagent_directories")?;
        }
        Ok(())
    }

    /// The state stored of sub-agent `child`, as JSON text.
    fn subagent_state(&self, child: SessionKey) -> Result<Option<String>> {
        Ok(self
            .transaction
            .prepare_cached("SELECT subagent_state FROM sessions WHERE id = ?1")?
            .query_row([child.0], |row| row.get(0))
            .optional()?
            .flatten())
    }

    /// `column` of `session`'s descendants that inherit it (their `told` is not set, nor that of
    /// any session between) becomes `session`'s.
    fn inherited(&mut self, session: SessionKey, column: &str, told: &str) -> Result<()> {
        let changed: Vec<i64> = self
            .transaction
            .prepare_cached(&format!(
                "WITH RECURSIVE inheriting (id) AS (
                   SELECT id FROM sessions WHERE parent = ?1 AND {told} IS NULL
                   UNION SELECT s.id FROM sessions s JOIN inheriting i ON s.parent = i.id WHERE s.{told} IS NULL)
                 UPDATE sessions SET {column} = (SELECT p.{column} FROM sessions p WHERE p.id = ?1), rev = ?2
                 WHERE id IN inheriting AND {column} IS NOT (SELECT p.{column} FROM sessions p WHERE p.id = ?1)
                 RETURNING id"
            ))?
            .query_map(params![session.0, self.revision.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in changed {
            self.touch(Entity::Session, id.to_string());
        }
        Ok(())
    }

    /// Session `key` asks the user something: it and its ancestors (a sub-agent's question is its
    /// tree's) are unread.
    fn asks(&mut self, key: SessionKey) -> Result<()> {
        let changed: Vec<i64> = self
            .transaction
            .prepare_cached(
                "WITH RECURSIVE up (id, parent) AS (
                   SELECT id, parent FROM sessions WHERE id = ?1
                   UNION SELECT s.id, s.parent FROM sessions s JOIN up ON s.id = up.parent)
                 UPDATE sessions SET unread = 1, rev = ?2 WHERE id IN (SELECT id FROM up) AND unread = 0 RETURNING id",
            )?
            .query_map(params![key.0, self.revision.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in changed {
            self.touch(Entity::Session, id.to_string());
        }
        Ok(())
    }

    /// Session `key`'s system prompt reached its agent before a prompt's text: the agent took that
    /// prompt. True once only, when it has one that had not reached the agent yet (it is then
    /// recorded as [`SystemPromptSent::Prompt`], and no longer pending).
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn mark_system_prompt_sent(&mut self, key: SessionKey) -> Result<bool> {
        let marked = self.transaction.execute(
            "UPDATE sessions SET system_prompt_sent = 'prompt', rev = ?2
             WHERE id = ?1 AND system_prompt IS NOT NULL AND system_prompt_sent IS NULL",
            params![key.0, self.revision.0],
        )? > 0;
        if marked {
            self.touch(Entity::Session, key.0.to_string());
        }
        Ok(marked)
    }

    /// Deletes session `key` and its transcript, and its sub-agents' sessions with theirs. Returns
    /// whether it was stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn delete_session(&mut self, key: SessionKey) -> Result<bool> {
        // Its sub-agents go with it (the foreign key's cascade): told gone too.
        let mut gone: Vec<i64> = self
            .transaction
            .prepare_cached(sql::DESCENDANTS)?
            .query_map([key.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let deleted = self
            .transaction
            .execute("DELETE FROM sessions WHERE id = ?1", [key.0])?
            > 0;
        if deleted {
            gone.push(key.0);
            for id in gone {
                self.session_rows.remove(&id);
                self.touch(Entity::Session, id.to_string());
                self.touch(Entity::Transcript, id.to_string());
            }
        }
        Ok(deleted)
    }

    /// Session `key`, started by its first message, is its starter's: listed from now on.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn kept(&mut self, key: SessionKey) -> Result<()> {
        self.transaction.execute(
            "UPDATE sessions SET starting = 0 WHERE id = ?1 AND starting = 1",
            params![key.0],
        )?;
        self.touch(Entity::Session, key.0.to_string());
        Ok(())
    }

    /// The sessions left starting, never kept (the app quit while they started): to delete.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn left_starting(&mut self) -> Result<Vec<SessionKey>> {
        let mut statement = self.transaction.prepare("SELECT id FROM sessions WHERE starting = 1")?;
        let keys = statement
            .query_map([], |row| row.get(0).map(SessionKey))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(keys)
    }

    /// Every open session becomes detached (no agent runs: Gargouille just started), its
    /// sub-agents with it (their activity forgotten), and what any agent asked that still waited
    /// is closed ([`CloseReason::Stopped`]). Returns the sessions detached (not their sub-agents). Only the requests still waiting are read (an index of them), never every
    /// transcript.
    ///
    /// # Errors
    ///
    /// When a statement fails or a stored entry is corrupt.
    pub fn detach_open_sessions(&mut self, now: Timestamp) -> Result<Vec<SessionKey>> {
        // Their sub-agents follow them.
        let keys: Vec<SessionKey> = self
            .transaction
            .prepare("SELECT id FROM sessions WHERE status = 'open' AND parent IS NULL ORDER BY id")?
            .query_map([], |row| row.get(0).map(SessionKey))?
            .collect::<rusqlite::Result<_>>()?;
        for key in &keys {
            self.set_session_status(*key, SessionStatus::Detached, now)?;
            self.forget_subagent_activity(*key)?;
        }
        let waiting: Vec<(i64, i64, String)> = self
            .transaction
            .prepare(sql::WAITING)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (session, seq, content) in waiting {
            let mut entry: Entry = from_json(&content, "session_entries.content")?;
            close_request(&mut entry, CloseReason::Stopped);
            self.put_entry(SessionKey(session), seq, &entry, now)?;
        }
        Ok(keys)
    }

    /// Adds what the user did on an item (`event`) to session `key`'s transcript: an entry of its
    /// own, which changes the session but says nothing in it. Nothing happens when the session is
    /// not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn add_item_event(&mut self, key: SessionKey, event: &ItemEvent, now: Timestamp) -> Result<()> {
        if self.has_session(key)? {
            self.insert_entry(key, None, &Entry::ItemEvent(event.clone()), now)?;
        }
        Ok(())
    }

    /// Session `key`'s item events up to entry `through` (an [`UntoldEvent::seq`]) were told to
    /// its agent: a prompt carrying them was taken. Not a change of its transcript, which does
    /// not show it.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn mark_item_events_told(&mut self, key: SessionKey, through: i64) -> Result<()> {
        self.transaction
            .prepare_cached("UPDATE session_entries SET told = 1 WHERE session = ?1 AND told = 0 AND seq <= ?2")?
            .execute(params![key.0, through])?;
        Ok(())
    }

    /// Adds the user's prompt, plain text, to session `key`'s transcript, as they wrote it.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn add_user_message(&mut self, key: SessionKey, text: &str, now: Timestamp) -> Result<()> {
        if self.has_session(key)? {
            self.insert_message(key, MessageRole::User, None, text, now)?;
        }
        Ok(())
    }

    /// Adds the user's prompt to session `key`'s transcript, as they wrote it: one message, its
    /// text blocks joined by a blank line. A prompt of more than one text block also keeps each
    /// block (`session_prompt_blocks`); an image's, audio's or embedded resource's payload is
    /// stored apart, once per content (by its SHA-256), never in the entry's row.
    ///
    /// An empty prompt, a block holding more than [`MAX_BLOCK_BYTES`] or a prompt more than
    /// [`MAX_PROMPT_BYTES`] (counted as [`PromptContent::counted_bytes`]) is refused, and nothing
    /// written: the engine checks prompts before, this keeps the database safe all the same.
    ///
    /// # Errors
    ///
    /// [`Error::Unstorable`] for a prompt empty or too large; when a statement fails, or a size
    /// does not fit SQLite's integers.
    pub fn add_user_prompt(&mut self, key: SessionKey, prompt: &[PromptContent], now: Timestamp) -> Result<()> {
        storable(prompt)?;
        if !self.has_session(key)? {
            return Ok(());
        }
        if let [PromptContent::Text(text)] = prompt {
            return self.insert_message(key, MessageRole::User, None, text, now);
        }
        let text = prompt
            .iter()
            .filter_map(|block| match block {
                PromptContent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let seq = self.insert_message_at(key, MessageRole::User, None, &text, now)?;
        for (index, block) in prompt.iter().enumerate() {
            self.insert_prompt_block(key, seq, index, block)?;
        }
        Ok(())
    }

    /// Block `index` of the prompt of message `seq`: described, its payload stored once.
    fn insert_prompt_block(&mut self, key: SessionKey, seq: i64, index: usize, block: &PromptContent) -> Result<()> {
        let index = sql_int(index, "session_prompt_blocks.idx")?;
        let mut row = BlockRow::default();
        match block {
            PromptContent::Text(text) => {
                row.kind = "text";
                row.text = Some(text);
            }
            PromptContent::ResourceLink {
                uri,
                name,
                mime_type,
                title,
                description,
                size,
            } => {
                row.kind = "resource_link";
                row.uri = Some(uri);
                row.name = Some(name);
                row.title = title.as_deref();
                row.description = description.as_deref();
                row.mime_type = mime_type.as_deref();
                row.size = size
                    .map(|size| sql_int(size, "session_prompt_blocks.size"))
                    .transpose()?;
            }
            PromptContent::Image { data, mime_type, uri } => {
                row.kind = "image";
                row.uri = uri.as_deref();
                row.mime_type = Some(mime_type);
                row.payload = Some(data.as_bytes());
            }
            PromptContent::Audio { data, mime_type } => {
                row.kind = "audio";
                row.mime_type = Some(mime_type);
                row.payload = Some(data.as_bytes());
            }
            PromptContent::Resource { uri, mime_type, body } => {
                row.kind = "resource";
                row.uri = Some(uri);
                row.mime_type = mime_type.as_deref();
                let (resource, payload) = match body {
                    ResourceBody::Text(text) => ("text", text.as_bytes()),
                    ResourceBody::Blob(data) => ("blob", data.as_bytes()),
                };
                row.resource = Some(resource);
                row.payload = Some(payload);
            }
        }
        let (payload, bytes) = match row.payload {
            Some(data) => (
                Some(self.payload(data)?),
                Some(sql_int(data.len(), "session_prompt_blocks.bytes")?),
            ),
            None => (None, None),
        };
        self.transaction
            .prepare_cached(
                "INSERT INTO session_prompt_blocks (session, seq, idx, kind, text, uri, name, title, description,
                                                    mime_type, size, resource, payload, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?
            .execute(params![
                key.0,
                seq,
                index,
                row.kind,
                row.text,
                row.uri,
                row.name,
                row.title,
                row.description,
                row.mime_type,
                row.size,
                row.resource,
                payload,
                bytes,
            ])?;
        Ok(())
    }

    /// The stored payload holding `data`: the one already there with the same SHA-256, else a new
    /// one. Its id.
    fn payload(&mut self, data: &[u8]) -> Result<i64> {
        let hash: [u8; 32] = Sha256::digest(data).into();
        let stored: Option<i64> = self
            .transaction
            .prepare_cached(sql::PAYLOAD_BY_HASH)?
            .query_row([hash.as_slice()], |row| row.get(0))
            .optional()?;
        if let Some(id) = stored {
            return Ok(id);
        }
        Ok(self
            .transaction
            .prepare_cached("INSERT INTO prompt_payloads (hash, data) VALUES (?1, ?2) RETURNING id")?
            .query_row(params![hash.as_slice(), data], |row| row.get(0))?)
    }

    /// Records the user's answer to permission request `id` of session `key`.
    ///
    /// # Errors
    ///
    /// When a statement fails or the stored entry is corrupt.
    pub fn record_permission_answer(
        &mut self,
        key: SessionKey,
        id: RequestId,
        answer: &PermissionAnswer,
        now: Timestamp,
    ) -> Result<()> {
        self.patch_request(key, "permission", id, now, |entry| match entry {
            Entry::Permission { answer: stored, .. } if stored.as_ref() != Some(answer) => {
                *stored = Some(answer.clone());
                true
            }
            _ => false,
        })
        .map(drop)
    }

    /// Records the user's answer to question `id` of session `key`.
    ///
    /// # Errors
    ///
    /// When a statement fails or the stored entry is corrupt.
    pub fn record_question_answer(
        &mut self,
        key: SessionKey,
        id: RequestId,
        answer: &QuestionAnswer,
        now: Timestamp,
    ) -> Result<()> {
        self.patch_request(key, "question", id, now, |entry| match entry {
            Entry::Question { answer: stored, .. } if stored.as_ref() != Some(answer) => {
                *stored = Some(answer.clone());
                true
            }
            _ => false,
        })
        .map(drop)
    }

    /// Folds `update`, told by session `key`'s agent at `now`, into the session (see the module).
    /// Nothing happens when the session is not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails or a stored entry is corrupt.
    pub fn apply_update(&mut self, key: SessionKey, update: &Update, now: Timestamp) -> Result<()> {
        if !self.has_session(key)? {
            return Ok(());
        }
        match update {
            Update::Message(chunk) if chunk.replaces => {
                self.replace_message(key, chunk.role, chunk.id.as_deref(), &chunk.text, now)
            }
            Update::Message(chunk) => self.add_chunk(key, chunk.role, chunk.id.as_deref(), &chunk.text, now),
            Update::ToolCall(call) => self.tool_call_patched(key, &[call], now),
            Update::Plan { id, plan } => {
                let content = to_json(&StoredEntry::Plan { id, plan }, "session_entries.content")?;
                match self.latest(key, "plan", id)? {
                    Some((seq, _)) => self.put_content(key, seq, &content, false, now),
                    None => self
                        .insert_content(key, "plan", Some(id), &content, false, now)
                        .map(drop),
                }
            }
            Update::PlanRemoved { id } => {
                if let Some((seq, _)) = self.latest(key, "plan", id)? {
                    self.transaction.execute(
                        "DELETE FROM session_entries WHERE session = ?1 AND seq = ?2",
                        params![key.0, seq],
                    )?;
                    self.entry_changed(key, seq, now, false);
                }
                Ok(())
            }
            Update::Notice {
                severity,
                title,
                description,
            } => {
                let entry = Entry::Notice {
                    severity: severity.clone(),
                    title: title.clone(),
                    description: description.clone(),
                };
                self.insert_entry(key, None, &entry, now).map(drop)
            }
            Update::PermissionRequested(request) => {
                let content = self.permission_content(key, request)?;
                self.insert_content(key, "permission", Some(&request.id.0.to_string()), &content, true, now)?;
                self.asks(key)
            }
            Update::QuestionAsked(question) => {
                let content = to_json(
                    &StoredEntry::Question {
                        question,
                        answer: None,
                        closed: None,
                    },
                    "session_entries.content",
                )?;
                self.insert_content(key, "question", Some(&question.id.0.to_string()), &content, true, now)?;
                self.asks(key)
            }
            Update::Subagent(update) => self.announce_subagent(key, update, now).map(drop),
            Update::SessionMessage(SessionMessage { id, .. }) | Update::SessionMessageChunk { id, .. } => {
                self.patched_session_message(key, id, &[update], now)
            }
            Update::Background(listed) => self.background_listed(key, listed.as_deref()),
            Update::Terminal(update) => self.terminal_patched(key, update, now),
            Update::TerminalOutput { id, data } => self.terminal_appended(key, id, 0, &[data.as_bytes()], now),
            Update::RequestAnswered { id, answer } => match answer {
                RequestAnswer::Permission(answer) => self.record_permission_answer(key, *id, answer, now),
                RequestAnswer::Question(answer) => self.record_question_answer(key, *id, answer, now),
            },
            Update::RequestClosed { id, why } => {
                // A permission request or a question: never both.
                if !self.patch_request(key, "permission", *id, now, |entry| close_request(entry, *why))? {
                    self.patch_request(key, "question", *id, now, |entry| close_request(entry, *why))?;
                }
                Ok(())
            }
            told => self.apply_told(key, told, now),
        }
    }

    /// Appends `text`, chunks of one message of session `key` (its `role` and `id`) folded
    /// together, as [`Update::Message`] would each in turn; when `replaces`, `text` replaces the
    /// message's (a whole-message update, then the chunks after it). Nothing happens when the
    /// session is not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn append_message(
        &mut self,
        key: SessionKey,
        role: MessageRole,
        id: Option<&str>,
        text: &str,
        replaces: bool,
        now: Timestamp,
    ) -> Result<()> {
        if self.has_session(key)? {
            if replaces {
                self.replace_message(key, role, id, text, now)?;
            } else {
                self.add_chunk(key, role, id, text, now)?;
            }
        }
        Ok(())
    }

    /// A whole message: it replaces the text of the session's latest message with this id and
    /// role, where it is; else a new one. Without an id, as a chunk.
    fn replace_message(
        &mut self,
        key: SessionKey,
        role: MessageRole,
        id: Option<&str>,
        text: &str,
        now: Timestamp,
    ) -> Result<()> {
        let Some(id) = id else {
            return self.add_chunk(key, role, None, text, now);
        };
        let seq: Option<i64> = self
            .transaction
            .prepare_cached(sql::MESSAGE)?
            .query_row(params![key.0, id, role_str(role)], |row| row.get(0))
            .optional()?;
        match seq {
            Some(seq) => {
                self.transaction
                    .prepare_cached(
                        "UPDATE session_entries SET text = ?3, updated_at = ?4 WHERE session = ?1 AND seq = ?2",
                    )?
                    .execute(params![key.0, seq, text, now.0])?;
                self.entry_changed(key, seq, now, true);
                Ok(())
            }
            None => self.insert_message(key, role, Some(id), text, now),
        }
    }

    /// Patches a tool call of session `key` with `patches`, in order, all with the same id: as
    /// [`Update::ToolCall`] would each in turn, its entry written once. Its body is written only
    /// when a patch changes it. Nothing happens when the session is not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails or the stored entry is corrupt.
    pub fn patch_tool_call(&mut self, key: SessionKey, patches: &[&ToolCall], now: Timestamp) -> Result<()> {
        if self.has_session(key)? {
            self.tool_call_patched(key, patches, now)?;
        }
        Ok(())
    }

    /// Appends `pieces` to the summary of compaction `id` of session `key`: as
    /// [`Update::CompactionSummary`] would each in turn, its entry written once. Nothing happens
    /// when the session is not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails or the stored entry is corrupt.
    pub fn append_compaction_summary<'p>(
        &mut self,
        key: SessionKey,
        id: &str,
        pieces: impl IntoIterator<Item = &'p SummaryContent>,
        now: Timestamp,
    ) -> Result<()> {
        if self.has_session(key)? {
            self.patch_compaction(key, id, now, |_, summary, _| {
                summary.extend(pieces.into_iter().cloned());
            })?;
        }
        Ok(())
    }

    /// Patches message `id` of session `key`, to or from another session, with `updates` in order
    /// ([`Update::SessionMessage`], [`Update::SessionMessageChunk`] naming it; others are
    /// ignored): as each would in turn, its entry written once. Nothing happens when the session is
    /// not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails or the stored entry is corrupt.
    pub fn patch_session_message(
        &mut self,
        key: SessionKey,
        id: &str,
        updates: &[&Update],
        now: Timestamp,
    ) -> Result<()> {
        if self.has_session(key)? {
            self.patched_session_message(key, id, updates, now)?;
        }
        Ok(())
    }

    fn patched_session_message(
        &mut self,
        key: SessionKey,
        id: &str,
        updates: &[&Update],
        now: Timestamp,
    ) -> Result<()> {
        let stored = self
            .latest(key, "session_message", id)?
            .map(|(seq, content)| Ok::<_, Error>((seq, from_json::<Entry>(&content, "session_entries.content")?)))
            .transpose()?;
        let (seq, mut entry) = match stored {
            Some((seq, entry @ Entry::SessionMessage { .. })) => (Some(seq), entry),
            _ => (
                None,
                Entry::SessionMessage {
                    id: id.to_owned(),
                    sender: None,
                    recipient: None,
                    sender_message: None,
                    recipient_message: None,
                    content: Vec::new(),
                },
            ),
        };
        let Entry::SessionMessage {
            sender,
            recipient,
            sender_message,
            recipient_message,
            content,
            ..
        } = &mut entry
        else {
            unreachable!("a session message")
        };
        for update in updates {
            match update {
                Update::SessionMessage(message) if message.id == id => {
                    apply_patch_option(sender, &message.sender);
                    apply_patch_option(recipient, &message.recipient);
                    apply_patch_option(sender_message, &message.sender_message);
                    apply_patch_option(recipient_message, &message.recipient_message);
                    apply_patch(content, &message.content, Vec::new);
                }
                Update::SessionMessageChunk { id: of, content: piece } if of == id => match (content.last_mut(), piece)
                {
                    (Some(SessionContent::Text(text)), SessionContent::Text(more)) => text.push_str(more),
                    _ => content.push(piece.clone()),
                },
                _ => {}
            }
        }
        match seq {
            Some(seq) => self.put_entry(key, seq, &entry, now),
            None => self.insert_entry(key, Some(id), &entry, now).map(drop),
        }
    }

    /// What `apply_update` folds into the session's row or patched entries: the latest config
    /// options, commands and usage, compactions, the title, the state.
    fn apply_told(&mut self, key: SessionKey, update: &Update, now: Timestamp) -> Result<()> {
        match update {
            Update::ConfigOptions(options) => {
                let options = to_json(options, "sessions.config_options")?;
                self.latest_state(key, "config_options = ?2", "config_options IS NOT ?2", &[&options])
            }
            Update::Commands(commands) => {
                let commands = to_json(commands, "sessions.commands")?;
                self.latest_state(key, "commands = ?2", "commands IS NOT ?2", &[&commands])
            }
            Update::Usage { used, size, cost } => {
                let (used, size) = (
                    i64::try_from(*used).unwrap_or(i64::MAX),
                    i64::try_from(*size).unwrap_or(i64::MAX),
                );
                let cost = match cost {
                    // The cost told before stays.
                    Patch::Unchanged => {
                        return self.latest_state(
                            key,
                            "usage_used = ?2, usage_size = ?3",
                            "(usage_used, usage_size) IS NOT (?2, ?3)",
                            &[&used, &size],
                        );
                    }
                    Patch::Cleared => None,
                    Patch::Set(cost) => Some(cost),
                };
                let (amount, currency) = (cost.map(|cost| cost.amount), cost.map(|cost| &cost.currency));
                self.latest_state(
                    key,
                    "usage_used = ?2, usage_size = ?3, cost_amount = ?4, cost_currency = ?5",
                    "(usage_used, usage_size, cost_amount, cost_currency) IS NOT (?2, ?3, ?4, ?5)",
                    &[&used, &size, &amount, &currency],
                )
            }
            Update::Compaction {
                id,
                status,
                summary,
                error,
            } => self.patch_compaction(key, id, now, |stored_status, stored_summary, stored_error| {
                if let Some(status) = status {
                    stored_status.clone_from(status);
                }
                apply_patch(stored_summary, summary, Vec::new);
                apply_patch_option(stored_error, error);
            }),
            Update::CompactionSummary { id, content } => {
                self.patch_compaction(key, id, now, |_, summary, _| summary.push(content.clone()))
            }
            Update::SessionInfo { title, .. } => match title {
                Patch::Unchanged => Ok(()),
                Patch::Cleared => self
                    .update_session(
                        key,
                        "agent_title = NULL, updated_at = ?2",
                        "agent_title IS NOT NULL",
                        &[&now.0],
                    )
                    .map(drop),
                Patch::Set(title) => self
                    .update_session(
                        key,
                        "agent_title = ?2, updated_at = ?3",
                        "agent_title IS NOT ?2",
                        &[title, &now.0],
                    )
                    .map(drop),
            },
            Update::State(SessionState::Idle { .. } | SessionState::RequiresAction) => {
                self.set_session_unread(key, true).map(drop)
            }
            Update::State(SessionState::Running | SessionState::Unknown)
            | Update::Other
            | Update::SignInStatus(_)
            | Update::Message(_)
            | Update::ToolCall(_)
            | Update::Plan { .. }
            | Update::PlanRemoved { .. }
            | Update::Notice { .. }
            | Update::PermissionRequested(_)
            | Update::QuestionAsked(_)
            | Update::RequestAnswered { .. }
            | Update::RequestClosed { .. }
            | Update::Subagent(_)
            | Update::SessionMessage(_)
            | Update::SessionMessageChunk { .. }
            | Update::Background(_)
            | Update::Terminal(_)
            | Update::TerminalOutput { .. } => Ok(()),
        }
    }

    /// The latest of what the agent tells about session `key` changed: its transcript, not its
    /// entries.
    fn latest_state(&mut self, key: SessionKey, set: &str, when: &str, values: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let mut all: Vec<&dyn rusqlite::ToSql> = vec![&key.0];
        all.extend_from_slice(values);
        let changed = self.transaction.execute(
            &format!("UPDATE sessions SET {set} WHERE id = ?1 AND ({when})"),
            all.as_slice(),
        )?;
        if changed > 0 {
            self.touch(Entity::Transcript, key.0.to_string());
        }
        Ok(())
    }

    /// A chunk of a message: appended to the message it continues, else a new one.
    fn add_chunk(
        &mut self,
        key: SessionKey,
        role: MessageRole,
        id: Option<&str>,
        text: &str,
        now: Timestamp,
    ) -> Result<()> {
        // With an id, the session's last message, whatever came since (a tool call): an index
        // finds it without reading what came since. Without, the transcript's last entry only.
        let last: Option<(i64, Option<String>, Option<String>)> = self
            .transaction
            .prepare_cached(if id.is_some() {
                sql::LAST_MESSAGE
            } else {
                sql::LAST_ENTRY
            })?
            .query_row([key.0], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?;
        match last {
            Some((seq, Some(last_role), last_id)) if last_role == role_str(role) && last_id.as_deref() == id => {
                self.transaction
                    .prepare_cached(
                        "UPDATE session_entries SET text = text || ?3, updated_at = ?4 WHERE session = ?1 AND seq = ?2",
                    )?
                    .execute(params![key.0, seq, text, now.0])?;
                self.entry_changed(key, seq, now, true);
                Ok(())
            }
            _ => self.insert_message(key, role, id, text, now),
        }
    }

    fn insert_message(
        &mut self,
        key: SessionKey,
        role: MessageRole,
        id: Option<&str>,
        text: &str,
        now: Timestamp,
    ) -> Result<()> {
        self.insert_message_at(key, role, id, text, now).map(drop)
    }

    /// Inserts a message; its place.
    fn insert_message_at(
        &mut self,
        key: SessionKey,
        role: MessageRole,
        id: Option<&str>,
        text: &str,
        now: Timestamp,
    ) -> Result<i64> {
        let seq: i64 = self
            .transaction
            .prepare_cached(
                "INSERT INTO session_entries (session, seq, kind, ref, role, text, at, updated_at)
                 VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM session_entries WHERE session = ?1), 'message',
                         ?2, ?3, ?4, ?5, ?5)
                 RETURNING seq",
            )?
            .query_row(params![key.0, id, role_str(role), text, now.0], |row| row.get(0))?;
        self.entry_changed(key, seq, now, true);
        Ok(seq)
    }

    /// Entry `seq` of session `key` changed at `now` (a message, when `message`): its transcript
    /// is touched from it on; the session's row follows when the transaction ends.
    fn entry_changed(&mut self, key: SessionKey, seq: i64, now: Timestamp, message: bool) {
        let row = self.session_rows.entry(key.0).or_insert(SessionRow {
            updated_at: now.0,
            last_message_at: None,
        });
        row.updated_at = row.updated_at.max(now.0);
        if message {
            row.last_message_at = Some(row.last_message_at.map_or(now.0, |at| at.max(now.0)));
        }
        self.touch_from(Entity::Transcript, key.0.to_string(), seq);
        self.touch(Entity::Session, key.0.to_string());
    }

    /// Writes the rows of the sessions whose entries changed: once each, whatever changed
    /// ([`crate::Store::write`] calls it before committing).
    pub(crate) fn finish(&mut self) -> Result<()> {
        if self.session_rows.is_empty() {
            return Ok(());
        }
        let rows = std::mem::take(&mut self.session_rows);
        let mut statement = self.transaction.prepare_cached(
            "UPDATE sessions SET updated_at = max(updated_at, ?2), last_message_at = coalesce(?3, last_message_at),
                                 rev = ?4
             WHERE id = ?1",
        )?;
        for (id, row) in rows {
            statement.execute(params![id, row.updated_at, row.last_message_at, self.revision.0])?;
        }
        Ok(())
    }

    /// Inserts an entry of `kind` (not a message) with `content`; its place.
    fn insert_content(
        &mut self,
        key: SessionKey,
        kind: &str,
        reference: Option<&str>,
        content: &str,
        waiting: bool,
        now: Timestamp,
    ) -> Result<i64> {
        let seq: i64 = self
            .transaction
            .prepare_cached(
                "INSERT INTO session_entries (session, seq, kind, ref, content, at, updated_at, waiting, told)
                 VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM session_entries WHERE session = ?1), ?2, ?3, ?4,
                         ?5, ?5, ?6, CASE ?2 WHEN 'item_event' THEN 0 END)
                 RETURNING seq",
            )?
            .query_row(params![key.0, kind, reference, content, now.0, waiting], |row| {
                row.get(0)
            })?;
        self.entry_changed(key, seq, now, false);
        Ok(seq)
    }

    fn insert_entry(&mut self, key: SessionKey, reference: Option<&str>, entry: &Entry, now: Timestamp) -> Result<i64> {
        let content = to_json(entry, "session_entries.content")?;
        self.insert_content(key, kind_of(entry), reference, &content, is_waiting(entry), now)
    }

    fn put_content(&mut self, key: SessionKey, seq: i64, content: &str, waiting: bool, now: Timestamp) -> Result<()> {
        self.transaction
            .prepare_cached(
                "UPDATE session_entries SET content = ?3, updated_at = ?4, waiting = ?5 WHERE session = ?1 AND seq = ?2",
            )?
            .execute(params![key.0, seq, content, now.0, waiting])?;
        self.entry_changed(key, seq, now, false);
        Ok(())
    }

    fn put_entry(&mut self, key: SessionKey, seq: i64, entry: &Entry, now: Timestamp) -> Result<()> {
        let content = to_json(entry, "session_entries.content")?;
        self.put_content(key, seq, &content, is_waiting(entry), now)
    }

    /// The latest entry of `kind` named `reference` in session `key`: its place and content, as
    /// stored.
    fn latest(&self, key: SessionKey, kind: &str, reference: &str) -> Result<Option<(i64, String)>> {
        latest(self.transaction, key, kind, reference)
    }

    /// `patches` folded into the tool call they name, in order: its entry written once, its body
    /// only when a patch changes it.
    fn tool_call_patched(&mut self, key: SessionKey, patches: &[&ToolCall], now: Timestamp) -> Result<()> {
        let Some(first) = patches.first() else {
            return Ok(());
        };
        let id = first.id.as_str();
        let stored = self
            .latest(key, "tool_call", id)?
            .map(|(seq, content)| Ok::<_, Error>((seq, tool_call_from(&content)?)))
            .transpose()?;
        let given = |field: fn(&ToolCall) -> bool| patches.iter().rev().find(|patch| field(patch));
        let stored_call = stored.as_ref().map(|(_, call)| call);
        let light = StoredCall {
            id,
            title: given(|patch| patch.title.is_some())
                .and_then(|patch| patch.title.as_deref())
                .or_else(|| stored_call.and_then(|call| call.title.as_deref())),
            kind: given(|patch| patch.kind.is_some())
                .and_then(|patch| patch.kind)
                .or_else(|| stored_call.and_then(|call| call.kind)),
            status: given(|patch| patch.status.is_some())
                .and_then(|patch| patch.status)
                .or_else(|| stored_call.and_then(|call| call.status)),
            content: None,
            locations: given(|patch| patch.locations.is_some())
                .and_then(|patch| patch.locations.as_deref())
                .or_else(|| stored_call.and_then(|call| call.locations.as_deref())),
            raw_input: None,
            capabilities: given(|patch| patch.capabilities.is_some())
                .and_then(|patch| patch.capabilities)
                .or_else(|| stored_call.and_then(|call| call.capabilities)),
        };
        let light = to_json(&StoredEntry::ToolCall(light), "session_entries.content")?;
        let seq = match &stored {
            Some((seq, _)) => {
                self.put_content(key, *seq, &light, false, now)?;
                *seq
            }
            None => self.insert_content(key, "tool_call", Some(id), &light, false, now)?,
        };
        let replaced = given(|patch| patch.content.is_some()).and_then(|patch| patch.content.as_deref());
        // What is appended after the last content given (or the stored one): read and written
        // whole, as content given is.
        let appending = patches
            .iter()
            .rposition(|patch| patch.content.is_some())
            .map_or(patches, |at| &patches[at..]);
        let content = if appending.iter().all(|patch| patch.appended.is_empty()) {
            replaced
                .map(|content| to_json(&content, "session_tool_bodies.content"))
                .transpose()?
        } else {
            let mut content = match replaced {
                Some(content) => content.to_vec(),
                None => match &stored {
                    Some((seq, _)) => tool_body(self.transaction, key, *seq)?
                        .and_then(|body| body.content)
                        .unwrap_or_default(),
                    None => Vec::new(),
                },
            };
            content.extend(appending.iter().flat_map(|patch| patch.appended.iter().cloned()));
            Some(to_json(&content, "session_tool_bodies.content")?)
        };
        let raw_input = given(|patch| patch.raw_input.is_some()).and_then(|patch| patch.raw_input.as_deref());
        if content.is_some() || raw_input.is_some() {
            self.transaction
                .prepare_cached(
                    "INSERT INTO session_tool_bodies (session, seq, content, raw_input) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (session, seq) DO UPDATE SET content = coalesce(excluded.content, content),
                                                               raw_input = coalesce(excluded.raw_input, raw_input)",
                )?
                .execute(params![key.0, seq, content, raw_input])?;
        }
        Ok(())
    }

    /// A permission request as stored: its tool call's id, and only what it says that the tool
    /// call's entry does not (all of it when the session has no such entry).
    fn permission_content(&self, key: SessionKey, request: &PermissionRequest) -> Result<String> {
        let tool_call = match &request.tool_call {
            Some(asked) => Some(self.permission_call(key, asked)?),
            None => None,
        };
        to_json(
            &StoredEntry::Permission {
                request: StoredRequest {
                    id: request.id,
                    session: &request.session,
                    tool_call,
                    options: &request.options,
                    title: request.title.as_deref(),
                    description: request.description.as_deref(),
                    command: request.command.as_deref(),
                },
                answer: None,
                closed: None,
            },
            "session_entries.content",
        )
    }

    /// A permission's tool call as stored: its id, and only what it says that the tool call's
    /// entry does not.
    fn permission_call<'a>(&self, key: SessionKey, asked: &'a ToolCall) -> Result<StoredCall<'a>> {
        let stored = whole_tool_call(self.transaction, key, &asked.id)?;
        let stored = stored.as_ref();
        Ok(StoredCall {
            id: &asked.id,
            title: unless_same(asked.title.as_deref(), stored.and_then(|call| call.title.as_deref())),
            kind: unless_same(asked.kind.as_ref(), stored.and_then(|call| call.kind.as_ref())).copied(),
            status: unless_same(asked.status.as_ref(), stored.and_then(|call| call.status.as_ref())).copied(),
            content: unless_same(
                asked.content.as_deref(),
                stored.and_then(|call| call.content.as_deref()),
            ),
            locations: unless_same(
                asked.locations.as_deref(),
                stored.and_then(|call| call.locations.as_deref()),
            ),
            raw_input: unless_same(
                asked.raw_input.as_deref(),
                stored.and_then(|call| call.raw_input.as_deref()),
            ),
            capabilities: unless_same(
                asked.capabilities.as_ref(),
                stored.and_then(|call| call.capabilities.as_ref()),
            )
            .copied(),
        })
    }

    fn patch_compaction(
        &mut self,
        key: SessionKey,
        id: &str,
        now: Timestamp,
        patch: impl FnOnce(&mut CompactionStatus, &mut Vec<SummaryContent>, &mut Option<String>),
    ) -> Result<()> {
        let stored = self
            .latest(key, "compaction", id)?
            .map(|(seq, content)| Ok::<_, Error>((seq, from_json::<Entry>(&content, "session_entries.content")?)))
            .transpose()?;
        let (seq, mut status, mut summary, mut error) = match stored {
            Some((
                seq,
                Entry::Compaction {
                    status, summary, error, ..
                },
            )) => (Some(seq), status, summary, error),
            _ => (None, CompactionStatus::InProgress, Vec::new(), None),
        };
        patch(&mut status, &mut summary, &mut error);
        let entry = Entry::Compaction {
            id: id.to_owned(),
            status,
            summary,
            error,
        };
        match seq {
            Some(seq) => self.put_entry(key, seq, &entry, now),
            None => self.insert_entry(key, Some(id), &entry, now).map(drop),
        }
    }

    /// The latest background list of session `key` (`None`: not reported): its row, when it
    /// changes.
    fn background_listed(&mut self, key: SessionKey, listed: Option<&[BackgroundWork]>) -> Result<()> {
        let listed = listed
            .map(|listed| to_json(&listed, "sessions.background"))
            .transpose()?;
        let changed = self
            .transaction
            .prepare_cached("UPDATE sessions SET background = ?2, rev = ?3 WHERE id = ?1 AND background IS NOT ?2")?
            .execute(params![key.0, listed, self.revision.0])?;
        if changed > 0 {
            self.touch(Entity::Session, key.0.to_string());
            self.touch(Entity::Transcript, key.0.to_string());
        }
        Ok(())
    }

    /// Terminal `id` of session `key`: its place and entry, as stored; one first seen has no
    /// place yet and nothing known.
    fn terminal_entry(&self, key: SessionKey, id: &str) -> Result<(Option<i64>, Terminal)> {
        match self.latest(key, "terminal", id)? {
            Some((seq, content)) => match from_json(&content, "session_entries.content")? {
                Entry::Terminal(terminal) => Ok((Some(seq), terminal)),
                _ => Err(Error::Corrupt {
                    column: "session_entries.content",
                    reason: "a terminal entry that is not a terminal".into(),
                }),
            },
            None => Ok((
                None,
                Terminal {
                    id: id.to_owned(),
                    ..Terminal::default()
                },
            )),
        }
    }

    /// Writes `terminal`'s entry at `seq`, or a new one; its place.
    fn put_terminal(&mut self, key: SessionKey, seq: Option<i64>, terminal: Terminal, now: Timestamp) -> Result<i64> {
        let id = terminal.id.clone();
        let entry = Entry::Terminal(terminal);
        match seq {
            Some(seq) => self.put_entry(key, seq, &entry, now).map(|()| seq),
            None => self.insert_entry(key, Some(&id), &entry, now),
        }
    }

    /// A terminal patched: its entry; its output replaced when the patch gives one (its last
    /// bytes kept).
    fn terminal_patched(&mut self, key: SessionKey, update: &TerminalUpdate, now: Timestamp) -> Result<()> {
        let (seq, mut terminal) = self.terminal_entry(key, &update.id)?;
        apply_patch_option(&mut terminal.command, &update.command);
        apply_patch_option(&mut terminal.cwd, &update.cwd);
        apply_patch_option(&mut terminal.size, &update.size);
        apply_patch_option(&mut terminal.exit, &update.exit);
        apply_patch(
            &mut terminal.capabilities,
            &update.capabilities,
            TerminalCapabilities::default,
        );
        let output = match &update.output {
            Patch::Unchanged => None,
            Patch::Cleared => Some(&[][..]),
            Patch::Set(data) => Some(data.as_bytes()),
        };
        let kept = output.map(|output| &output[output.len().saturating_sub(TERMINAL_OUTPUT_KEPT)..]);
        if let (Some(output), Some(kept)) = (output, kept) {
            terminal.output_bytes = kept.len() as u64;
            terminal.output_dropped = (output.len() - kept.len()) as u64;
        }
        let seq = self.put_terminal(key, seq, terminal, now)?;
        if let Some(kept) = kept {
            self.transaction
                .prepare_cached("DELETE FROM session_terminal_output WHERE session = ?1 AND seq = ?2")?
                .execute(params![key.0, seq])?;
            if !kept.is_empty() {
                self.transaction
                    .prepare_cached(
                        "INSERT INTO session_terminal_output (session, seq, idx, data) VALUES (?1, ?2, 0, ?3)",
                    )?
                    .execute(params![key.0, seq, kept])?;
            }
        }
        Ok(())
    }

    /// Appends `pieces`, bytes terminal `id` of session `key` wrote, in order, as one piece (see
    /// the module), after `skipped` bytes it wrote before them that are already dropped (the
    /// caller kept only the last ones): a terminal first seen is created. Only its last
    /// [`TERMINAL_OUTPUT_KEPT`] bytes are kept: the oldest are dropped, and counted. After such a
    /// gap (`skipped` > 0), or with as many bytes as are kept, what was kept is all dropped first
    /// (counted): new bytes are never stitched after older ones across a gap. Nothing happens
    /// when the session is not stored.
    ///
    /// # Errors
    ///
    /// When a statement fails or the stored entry is corrupt.
    pub fn append_terminal_output(
        &mut self,
        key: SessionKey,
        id: &str,
        skipped: u64,
        pieces: &[&[u8]],
        now: Timestamp,
    ) -> Result<()> {
        if self.has_session(key)? {
            self.terminal_appended(key, id, skipped, pieces, now)?;
        }
        Ok(())
    }

    fn terminal_appended(
        &mut self,
        key: SessionKey,
        id: &str,
        skipped: u64,
        pieces: &[&[u8]],
        now: Timestamp,
    ) -> Result<()> {
        let (seq, mut terminal) = self.terminal_entry(key, id)?;
        let total: usize = pieces.iter().map(|piece| piece.len()).sum();
        // Of these, only the last bytes can be kept.
        let mut skip = total.saturating_sub(TERMINAL_OUTPUT_KEPT);
        let mut data = Vec::with_capacity(total - skip);
        for piece in pieces {
            let from = skip.min(piece.len());
            skip -= from;
            data.extend_from_slice(&piece[from..]);
        }
        let mut dropped = terminal.output_dropped + skipped + (total - data.len()) as u64;
        // After a gap (bytes already dropped), or as many as are kept: what was kept goes, all of
        // it, never stitched before these.
        let replaced = skipped > 0 || data.len() >= TERMINAL_OUTPUT_KEPT;
        if replaced {
            dropped += terminal.output_bytes;
            terminal.output_bytes = 0;
        }
        // Room made: the oldest pieces deleted, the last one dropped from trimmed.
        let mut kept = usize::try_from(terminal.output_bytes).unwrap_or(usize::MAX) + data.len();
        let (mut deleted, mut trimmed) = (Vec::new(), None);
        if let Some(seq) = seq
            && !replaced
            && kept > TERMINAL_OUTPUT_KEPT
        {
            let mut statement = self.transaction.prepare_cached(sql::TERMINAL_OUTPUT_ROWS)?;
            let mut rows = statement.query(params![key.0, seq])?;
            while kept > TERMINAL_OUTPUT_KEPT {
                let Some(row) = rows.next()? else { break };
                let (idx, len): (i64, i64) = (row.get(0)?, row.get(1)?);
                let len = usize::try_from(len).unwrap_or(0);
                if kept - len >= TERMINAL_OUTPUT_KEPT {
                    deleted.push(idx);
                    kept -= len;
                    dropped += len as u64;
                } else {
                    let cut = kept - TERMINAL_OUTPUT_KEPT;
                    trimmed = Some((idx, cut));
                    kept -= cut;
                    dropped += cut as u64;
                }
            }
        }
        terminal.output_bytes = kept as u64;
        terminal.output_dropped = dropped;
        let known = seq.is_some();
        let seq = self.put_terminal(key, seq, terminal, now)?;
        if replaced && known {
            self.transaction
                .prepare_cached("DELETE FROM session_terminal_output WHERE session = ?1 AND seq = ?2")?
                .execute(params![key.0, seq])?;
        }
        for idx in deleted {
            self.transaction
                .prepare_cached("DELETE FROM session_terminal_output WHERE session = ?1 AND seq = ?2 AND idx = ?3")?
                .execute(params![key.0, seq, idx])?;
        }
        if let Some((idx, cut)) = trimmed {
            self.transaction
                .prepare_cached(
                    "UPDATE session_terminal_output SET data = substr(data, ?4 + 1)
                     WHERE session = ?1 AND seq = ?2 AND idx = ?3",
                )?
                .execute(params![key.0, seq, idx, i64::try_from(cut).unwrap_or(i64::MAX)])?;
        }
        if !data.is_empty() {
            let next: i64 = self
                .transaction
                .prepare_cached(sql::TERMINAL_OUTPUT_NEXT)?
                .query_row(params![key.0, seq], |row| row.get(0))?;
            self.transaction
                .prepare_cached(
                    "INSERT INTO session_terminal_output (session, seq, idx, data) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(params![key.0, seq, next, data])?;
        }
        Ok(())
    }

    /// Patches the latest request entry of `kind` with id `id` in session `key`, when there is one:
    /// written when `patch` says it changed it. Returns whether there was one.
    fn patch_request(
        &mut self,
        key: SessionKey,
        kind: &str,
        id: RequestId,
        now: Timestamp,
        patch: impl FnOnce(&mut Entry) -> bool,
    ) -> Result<bool> {
        let Some((seq, content)) = self.latest(key, kind, &id.0.to_string())? else {
            return Ok(false);
        };
        // As stored: a permission's tool call is not joined back.
        let mut entry: Entry = from_json(&content, "session_entries.content")?;
        if patch(&mut entry) {
            self.put_entry(key, seq, &entry, now)?;
        }
        Ok(true)
    }
}

/// The latest entry of `kind` named `reference` in session `key`: its place and content, as
/// stored.
fn latest(connection: &Connection, key: SessionKey, kind: &str, reference: &str) -> Result<Option<(i64, String)>> {
    Ok(connection
        .prepare_cached(sql::LATEST)?
        .query_row(params![key.0, kind, reference], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

/// A tool call's entry, without its body.
fn tool_call_from(content: &str) -> Result<ToolCall> {
    match from_json(content, "session_entries.content")? {
        Entry::ToolCall(call) => Ok(call),
        _ => Err(Error::Corrupt {
            column: "session_entries.content",
            reason: "a tool_call entry that is not a tool call".into(),
        }),
    }
}

/// Tool call `seq`'s body, if it has one.
fn tool_body(connection: &Connection, key: SessionKey, seq: i64) -> Result<Option<ToolCallContent>> {
    let body: Option<(Option<String>, Option<String>)> = connection
        .prepare_cached(sql::TOOL_BODY)?
        .query_row(params![key.0, seq], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    body.map(|(content, raw_input)| {
        Ok(ToolCallContent {
            content: content
                .map(|content| from_json(&content, "session_tool_bodies.content"))
                .transpose()?,
            raw_input,
        })
    })
    .transpose()
}

/// The latest tool call `id` of session `key`, whole (with its body).
fn whole_tool_call(connection: &Connection, key: SessionKey, id: &str) -> Result<Option<ToolCall>> {
    let Some((seq, content)) = latest(connection, key, "tool_call", id)? else {
        return Ok(None);
    };
    let mut call = tool_call_from(&content)?;
    if let Some(body) = tool_body(connection, key, seq)? {
        call.content = body.content;
        call.raw_input = body.raw_input;
    }
    Ok(Some(call))
}

/// A permission entry as stored, its tool call joined back: the session's tool call, with what
/// the request said beyond it.
fn join_permission(connection: &Connection, key: SessionKey, entry: &mut Entry) -> Result<()> {
    if let Entry::Permission { request, .. } = entry
        && let Some(asked) = &mut request.tool_call
        && let Some(mut call) = whole_tool_call(connection, key, &asked.id)?
    {
        merge_tool_call(&mut call, std::mem::take(asked));
        *asked = call;
    }
    Ok(())
}

/// Closes a request entry still waiting; returns whether it did.
fn close_request(entry: &mut Entry, why: CloseReason) -> bool {
    match entry {
        Entry::Permission { closed, .. } | Entry::Question { closed, .. } if closed.is_none() => {
            *closed = Some(why);
            true
        }
        _ => false,
    }
}

/// `patch` applied to `stored`: a field given replaces the stored one (moved, not copied).
fn merge_tool_call(stored: &mut ToolCall, patch: ToolCall) {
    let ToolCall {
        id: _,
        title,
        kind,
        status,
        content,
        locations,
        raw_input,
        capabilities,
        appended,
    } = patch;
    stored.title = title.or(stored.title.take());
    stored.capabilities = capabilities.or(stored.capabilities);
    stored.kind = kind.or(stored.kind);
    stored.status = status.or(stored.status);
    stored.content = content.or(stored.content.take());
    if !appended.is_empty() {
        stored.content.get_or_insert_default().extend(appended);
    }
    stored.locations = locations.or(stored.locations.take());
    stored.raw_input = raw_input.or(stored.raw_input.take());
}

/// A patch's value, `None` when cleared or unchanged (a new row).
fn patch_value<T>(patch: &Patch<T>) -> Option<&T> {
    match patch {
        Patch::Set(value) => Some(value),
        Patch::Unchanged | Patch::Cleared => None,
    }
}

/// Directories as stored: a JSON array of UTF-8 paths.
fn directories_json(directories: &[PathBuf]) -> Result<String> {
    let directories = directories
        .iter()
        .map(|path| path_text(path, "sessions.subagent_directories"))
        .collect::<Result<Vec<_>>>()?;
    to_json(&directories, "sessions.subagent_directories")
}

fn apply_patch<T: Clone>(stored: &mut T, patch: &Patch<T>, cleared: impl FnOnce() -> T) {
    match patch {
        Patch::Unchanged => {}
        Patch::Cleared => *stored = cleared(),
        Patch::Set(value) => *stored = value.clone(),
    }
}

fn apply_patch_option<T: Clone>(stored: &mut Option<T>, patch: &Patch<T>) {
    match patch {
        Patch::Unchanged => {}
        Patch::Cleared => *stored = None,
        Patch::Set(value) => *stored = Some(value.clone()),
    }
}

impl Reader<'_> {
    /// Every stored session but sub-agents' (see [`Reader::subagents`]), most recently changed
    /// first (an index in that order: no sort), as lists show them: not their system prompt.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn sessions(&self) -> Result<Vec<SessionSummary>> {
        let mut statement = self.connection.prepare_cached(sql::SESSIONS)?;
        let rows = statement.query_map([], |row| Ok(summary_from(row)))?;
        rows.map(|row| row?).collect()
    }

    /// The sub-agents session `parent` announced (its children, not theirs), in the order it did.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn subagents(&self, parent: SessionKey) -> Result<Vec<SessionSummary>> {
        let mut statement = self.connection.prepare_cached(sql::SUBAGENTS)?;
        let rows = statement.query_map([parent.0], |row| Ok(summary_from(row)))?;
        rows.map(|row| row?).collect()
    }

    /// The sub-agents `parent` announced, in the order it did, each with how far it is.
    ///
    /// # Errors
    ///
    /// When a query fails or a stored value is corrupt.
    pub fn subagents_progress(&self, parent: SessionKey) -> Result<Vec<SubagentProgress>> {
        let children = self.subagents(parent)?;
        if children.is_empty() {
            return Ok(Vec::new());
        }
        let wrote = self.last_prompt(parent)?;
        children
            .into_iter()
            .map(|summary| {
                Ok(SubagentProgress {
                    plan: self.session_plan(summary.key)?,
                    since_prompt: wrote.is_none_or(|at| summary.updated_at >= at),
                    summary,
                })
            })
            .collect()
    }

    /// When the user last wrote in session `key`.
    fn last_prompt(&self, key: SessionKey) -> Result<Option<Timestamp>> {
        Ok(self
            .connection
            .prepare_cached(sql::LAST_PROMPT)?
            .query_row([key.0], |row| row.get(0).map(Timestamp))
            .optional()?)
    }

    /// The session at the top of session `key`'s tree: itself for one without a parent. `None`
    /// when it is not stored.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn session_root(&self, key: SessionKey) -> Result<Option<SessionKey>> {
        Ok(self
            .connection
            .prepare_cached(sql::ROOT)?
            .query_row([key.0], |row| row.get(0).map(SessionKey))
            .optional()?)
    }

    /// Session `key`, if it is stored.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn session(&self, key: SessionKey) -> Result<Option<SessionSummary>> {
        self.connection
            .prepare_cached(sql::SESSION)?
            .query_row([key.0], |row| Ok(summary_from(row)))
            .optional()?
            .transpose()
    }

    /// Whether session `key` works in a folder Gargouille made for it
    /// ([`Writer::set_session_owns_folder`]); false for one not stored.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn session_owns_folder(&self, key: SessionKey) -> Result<bool> {
        Ok(self
            .connection
            .query_row("SELECT own_folder FROM sessions WHERE id = ?1", [key.0], |row| {
                row.get::<_, i64>(0)
            })
            .optional()?
            == Some(1))
    }

    /// Session `key`'s system prompt, if it is stored and has one.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn system_prompt(&self, key: SessionKey) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row("SELECT system_prompt FROM sessions WHERE id = ?1", [key.0], |row| {
                row.get(0)
            })
            .optional()?
            .flatten())
    }

    /// Session `key`'s system prompt while it is still to be sent with a prompt (stored, and not
    /// marked sent, [`Writer::mark_system_prompt_sent`]): one query, the engine asks before every
    /// prompt.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn pending_system_prompt(&self, key: SessionKey) -> Result<Option<String>> {
        Ok(self
            .connection
            .prepare_cached(sql::PENDING_SYSTEM_PROMPT)?
            .query_row([key.0], |row| row.get(0))
            .optional()?
            .flatten())
    }

    /// The sessions told what the user does on `item`: those about it and those linking it (not
    /// those only offered it), sub-agents' left out; in the order they were created.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn sessions_told_of(&self, item: &ItemKey) -> Result<Vec<SessionKey>> {
        let item = item.to_string();
        let mut told = std::collections::BTreeSet::new();
        for query in [sql::ABOUT, sql::LINKING] {
            for key in self
                .connection
                .prepare_cached(query)?
                .query_map([&item], |row| row.get(0))?
            {
                told.insert(key?);
            }
        }
        Ok(told.into_iter().map(SessionKey).collect())
    }

    /// What the user did on items in session `key` that no prompt its agent took told yet
    /// ([`Writer::mark_item_events_told`]), in order, each with when: what its agent is told with
    /// the user's next prompt.
    ///
    /// # Errors
    ///
    /// When the query fails, or an entry is corrupt.
    pub fn item_events_to_tell(&self, key: SessionKey) -> Result<Vec<UntoldEvent>> {
        let rows: Vec<(i64, i64, String)> = self
            .connection
            .prepare_cached(sql::EVENTS_TO_TELL)?
            .query_map([key.0], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter()
            .filter_map(
                |(seq, at, content)| match from_json(&content, "session_entries.content") {
                    Ok(Entry::ItemEvent(event)) => Some(Ok(UntoldEvent {
                        seq,
                        at: Timestamp(at),
                        event,
                    })),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                },
            )
            .collect()
    }

    /// The stored session of `agent` the agent names `agent_session`, if any.
    ///
    /// # Errors
    ///
    /// When the query fails.
    pub fn session_by_agent(&self, agent: &str, agent_session: &SessionId) -> Result<Option<SessionKey>> {
        Ok(self
            .connection
            .query_row(
                "SELECT id FROM sessions WHERE agent = ?1 AND agent_session = ?2",
                params![agent, agent_session.0],
                |row| row.get(0).map(SessionKey),
            )
            .optional()?)
    }

    /// Session `key` with its whole transcript (every entry, tool calls with their body), if it is
    /// stored. An open transcript reads a [`Window`] of it instead
    /// ([`Reader::transcript_window`]).
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn transcript(&self, key: SessionKey) -> Result<Option<Transcript>> {
        self.read_transcript(key, None)
    }

    /// Session `key` with the entries of its transcript `window` says, in order, if it is
    /// stored: its tool calls without their body ([`TranscriptEntry::body_bytes`] says its size;
    /// [`Reader::tool_call_content`] reads it); a permission's tool call is whole.
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn transcript_window(&self, key: SessionKey, window: Window) -> Result<Option<Transcript>> {
        self.read_transcript(key, Some(window))
    }

    /// The entries of the tool calls and terminals session `key`'s background list names
    /// ([`SessionSummary::background`]), in the list's order, without their body: what the list
    /// says runs, wherever it is in the transcript. Empty when the session is not stored, its
    /// agent does not report the list, or it names neither; an item whose entry is not stored is
    /// left out.
    ///
    /// # Errors
    ///
    /// When a query fails or a stored value is corrupt.
    pub fn background_entries(&self, key: SessionKey) -> Result<Vec<TranscriptEntry>> {
        let listed: Option<Option<String>> = self
            .connection
            .prepare_cached("SELECT background FROM sessions WHERE id = ?1")?
            .query_row([key.0], |row| row.get(0))
            .optional()?;
        let Some(Some(listed)) = listed else {
            return Ok(Vec::new());
        };
        let listed: Vec<BackgroundWork> = from_json(&listed, "sessions.background")?;
        let mut entries = Vec::new();
        for work in &listed {
            let (kind, id) = match work {
                BackgroundWork::ToolCall(id) => ("tool_call", id),
                BackgroundWork::Terminal(id) => ("terminal", id),
                BackgroundWork::Subagent(_) | BackgroundWork::Other { .. } => continue,
            };
            entries.extend(self.stored_entries(sql::ENTRY_BY_REF, params![key.0, kind, id], key)?);
        }
        Ok(entries)
    }

    /// The body of tool call `seq` of session `key`: its content and raw input. `None` when it
    /// has none (or there is no such tool call).
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn tool_call_content(&self, key: SessionKey, seq: i64) -> Result<Option<ToolCallContent>> {
        tool_body(self.connection, key, seq)
    }

    /// The output kept of terminal `seq` of session `key`: its last bytes (see
    /// [`TERMINAL_OUTPUT_KEPT`]; the entry says how many were dropped). `None` when there is no
    /// such terminal.
    ///
    /// # Errors
    ///
    /// When a statement fails.
    pub fn terminal_output(&self, key: SessionKey, seq: i64) -> Result<Option<Vec<u8>>> {
        let terminal: Option<i64> = self
            .connection
            .prepare_cached("SELECT 1 FROM session_entries WHERE session = ?1 AND seq = ?2 AND kind = 'terminal'")?
            .query_row(params![key.0, seq], |row| row.get(0))
            .optional()?;
        if terminal.is_none() {
            return Ok(None);
        }
        let mut statement = self.connection.prepare_cached(sql::TERMINAL_OUTPUT)?;
        let mut rows = statement.query(params![key.0, seq])?;
        let mut output = Vec::new();
        while let Some(row) = rows.next()? {
            let piece: Vec<u8> = row.get(0)?;
            output.extend_from_slice(&piece);
        }
        Ok(Some(output))
    }

    /// The steps of the checklist session `key` is on ([`Transcript::plan`]): of its checklists,
    /// the one that changed last. Empty without one, and once every step of it is done and the
    /// user wrote again.
    ///
    /// # Errors
    ///
    /// When a query fails or a stored value is corrupt.
    pub fn session_plan(&self, key: SessionKey) -> Result<Vec<PlanEntry>> {
        let rows: Vec<(String, i64)> = self
            .connection
            .prepare_cached(sql::PLANS)?
            .query_map([key.0], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut latest: Option<(Vec<PlanEntry>, i64)> = None;
        for (content, changed) in rows {
            let Entry::Plan {
                plan: Plan::Items(steps),
                ..
            } = from_json(&content, "session_entries.content")?
            else {
                continue;
            };
            // Changed at once, the last begun.
            if latest.as_ref().is_none_or(|(_, known)| changed > *known) {
                latest = Some((steps, changed));
            }
        }
        let Some((steps, changed)) = latest else {
            return Ok(Vec::new());
        };
        if steps.iter().any(|step| step.status != PlanStatus::Completed) {
            return Ok(steps);
        }
        Ok(if self.last_prompt(key)?.is_some_and(|at| at.0 > changed) {
            Vec::new()
        } else {
            steps
        })
    }

    fn read_transcript(&self, key: SessionKey, window: Option<Window>) -> Result<Option<Transcript>> {
        let Some(head) = self
            .connection
            .prepare_cached(sql::TRANSCRIPT_SESSION)?
            .query_row([key.0], |row| Ok(head_from(row)))
            .optional()?
            .transpose()?
        else {
            return Ok(None);
        };
        let limit = |count: usize| i64::try_from(count).unwrap_or(i64::MAX);
        let entries = match window {
            None => self.stored_entries(sql::ENTRIES, params![key.0], key)?,
            Some(Window::From(seq)) => self.stored_entries(sql::ENTRIES_FROM, params![key.0, seq], key)?,
            Some(Window::Last(count)) => {
                let mut entries = self.stored_entries(sql::ENTRIES_LAST, params![key.0, limit(count)], key)?;
                entries.reverse();
                entries
            }
            Some(Window::Before { seq, count }) => {
                let mut entries = self.stored_entries(sql::ENTRIES_BEFORE, params![key.0, seq, limit(count)], key)?;
                entries.reverse();
                entries
            }
        };
        let mut entries = entries;
        self.attach_prompt_blocks(key, &mut entries)?;
        let Head {
            summary,
            system_prompt,
            start,
            config_options,
            commands,
            usage,
        } = head;
        Ok(Some(Transcript {
            summary,
            system_prompt,
            start,
            entries,
            plan: self.session_plan(key)?,
            config_options,
            commands,
            usage,
        }))
    }

    /// Block `index` (from 0) of the user's prompt that is entry `seq` of session `key`, whole:
    /// its payload with it (an image's, audio's, an embedded resource's body), read here only.
    /// `None` when there is no such block (a prompt of one text block keeps none: its message's
    /// text is the block).
    ///
    /// # Errors
    ///
    /// When the query fails or a stored value is corrupt.
    pub fn prompt_content(&self, key: SessionKey, seq: i64, index: usize) -> Result<Option<PromptContent>> {
        let Ok(index) = i64::try_from(index) else {
            return Ok(None);
        };
        let row = self
            .connection
            .prepare_cached(sql::PROMPT_CONTENT)?
            .query_row(params![key.0, seq, index], |row| {
                Ok((
                    BlockRead {
                        kind: row.get(0)?,
                        text: row.get(1)?,
                        uri: row.get(2)?,
                        name: row.get(3)?,
                        title: row.get(4)?,
                        description: row.get(5)?,
                        mime_type: row.get(6)?,
                        size: row.get(7)?,
                        resource: row.get(8)?,
                        bytes: None,
                    },
                    row.get::<_, Option<Vec<u8>>>(9)?,
                ))
            })
            .optional()?;
        row.map(|(block, data)| block.content(data)).transpose()
    }

    /// The blocks of the user's prompts among `entries` (in order), read in one query over their
    /// places, without their payload.
    fn attach_prompt_blocks(&self, key: SessionKey, entries: &mut [TranscriptEntry]) -> Result<()> {
        let is_prompt = |entry: &TranscriptEntry| {
            matches!(
                entry.entry,
                Entry::Message {
                    role: MessageRole::User,
                    ..
                }
            )
        };
        let (Some(first), Some(last)) = (
            entries.iter().find(|entry| is_prompt(entry)).map(|entry| entry.seq),
            entries
                .iter()
                .rev()
                .find(|entry| is_prompt(entry))
                .map(|entry| entry.seq),
        ) else {
            return Ok(());
        };
        let mut statement = self.connection.prepare_cached(sql::PROMPT_BLOCKS)?;
        let rows = statement.query_map(params![key.0, first, last], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                BlockRead {
                    kind: row.get(1)?,
                    text: row.get(2)?,
                    uri: row.get(3)?,
                    name: row.get(4)?,
                    title: row.get(5)?,
                    description: row.get(6)?,
                    mime_type: row.get(7)?,
                    size: row.get(8)?,
                    resource: row.get(9)?,
                    bytes: row.get(10)?,
                },
            ))
        })?;
        for row in rows {
            let (seq, block) = row?;
            if let Ok(at) = entries.binary_search_by_key(&seq, |entry| entry.seq)
                && let Entry::Message { content, .. } = &mut entries[at].entry
            {
                content.push(block.block()?);
            }
        }
        Ok(())
    }

    /// The entries `sql` selects (see `entry_columns`), with `values`, in its order.
    fn stored_entries(
        &self,
        sql: &str,
        values: impl rusqlite::Params,
        key: SessionKey,
    ) -> Result<Vec<TranscriptEntry>> {
        let mut statement = self.connection.prepare_cached(sql)?;
        let rows = statement.query_map(values, |row| {
            Ok(Stored {
                seq: row.get(0)?,
                kind: row.get(1)?,
                reference: row.get(2)?,
                role: row.get(3)?,
                text: row.get(4)?,
                content: row.get(5)?,
                at: row.get(6)?,
                updated_at: row.get(7)?,
                body_bytes: row.get(8)?,
                body_content: row.get(9)?,
                body_raw_input: row.get(10)?,
            })
        })?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(self.entry_from(row?, key)?);
        }
        Ok(entries)
    }

    fn entry_from(&self, stored: Stored, key: SessionKey) -> Result<TranscriptEntry> {
        let Stored {
            seq,
            kind,
            reference,
            role,
            text,
            content,
            at,
            updated_at,
            body_bytes,
            body_content,
            body_raw_input,
        } = stored;
        let mut deferred = None;
        let entry = match (kind.as_str(), role, text, content) {
            ("message", Some(role), Some(text), _) => Entry::Message {
                role: role_from(&role)?,
                id: reference,
                text,
                content: Vec::new(),
            },
            (_, _, _, Some(content)) => {
                let mut entry: Entry = from_json(&content, "session_entries.content")?;
                match &mut entry {
                    Entry::ToolCall(call) if body_content.is_some() || body_raw_input.is_some() => {
                        call.content = body_content
                            .map(|content| from_json(&content, "session_tool_bodies.content"))
                            .transpose()?;
                        call.raw_input = body_raw_input;
                    }
                    Entry::ToolCall(_) => deferred = body_bytes.map(|bytes| u64::try_from(bytes).unwrap_or(0)),
                    Entry::Permission { .. } => join_permission(self.connection, key, &mut entry)?,
                    _ => {}
                }
                entry
            }
            _ => {
                return Err(Error::Corrupt {
                    column: "session_entries.content",
                    reason: format!("a {kind} entry without content"),
                });
            }
        };
        Ok(TranscriptEntry {
            seq,
            at: Timestamp(at),
            updated_at: Timestamp(updated_at),
            entry,
            body_bytes: deferred,
        })
    }
}

/// A prompt's block as read (`session_prompt_blocks`).
struct BlockRead {
    kind: String,
    text: Option<String>,
    uri: Option<String>,
    name: Option<String>,
    title: Option<String>,
    description: Option<String>,
    mime_type: Option<String>,
    size: Option<i64>,
    resource: Option<String>,
    /// Its payload's size (windows), not read with the payload.
    bytes: Option<i64>,
}

fn block_corrupt(reason: impl Into<String>) -> Error {
    Error::Corrupt {
        column: "session_prompt_blocks",
        reason: reason.into(),
    }
}

impl BlockRead {
    /// The block, described.
    fn block(self) -> Result<PromptBlock> {
        let bytes = u64::try_from(self.bytes.unwrap_or(0)).unwrap_or(0);
        let missing = |what: &str| block_corrupt(format!("a {} block without its {what}", self.kind));
        Ok(match self.kind.as_str() {
            "text" => PromptBlock::Text(self.text.ok_or_else(|| missing("text"))?),
            "resource_link" => PromptBlock::ResourceLink {
                uri: self.uri.ok_or_else(|| missing("uri"))?,
                name: self.name.ok_or_else(|| missing("name"))?,
                mime_type: self.mime_type,
                title: self.title,
                description: self.description,
                size: self.size.and_then(|size| u64::try_from(size).ok()),
            },
            "image" => PromptBlock::Image {
                mime_type: self.mime_type.ok_or_else(|| missing("MIME type"))?,
                uri: self.uri,
                bytes,
            },
            "audio" => PromptBlock::Audio {
                mime_type: self.mime_type.ok_or_else(|| missing("MIME type"))?,
                bytes,
            },
            "resource" => PromptBlock::Resource {
                uri: self.uri.ok_or_else(|| missing("uri"))?,
                mime_type: self.mime_type,
                text: self.resource.as_deref() == Some("text"),
                bytes,
            },
            other => return Err(block_corrupt(format!("unknown kind {other:?}"))),
        })
    }

    /// The block, whole, with `data`, its payload.
    fn content(self, data: Option<Vec<u8>>) -> Result<PromptContent> {
        let missing = |what: &str| block_corrupt(format!("a {} block without its {what}", self.kind));
        let payload = || data.ok_or_else(|| missing("payload"));
        Ok(match self.kind.as_str() {
            "text" => PromptContent::Text(self.text.ok_or_else(|| missing("text"))?),
            "resource_link" => PromptContent::ResourceLink {
                uri: self.uri.ok_or_else(|| missing("uri"))?,
                name: self.name.ok_or_else(|| missing("name"))?,
                mime_type: self.mime_type,
                title: self.title,
                description: self.description,
                size: self.size.and_then(|size| u64::try_from(size).ok()),
            },
            "image" => PromptContent::Image {
                data: payload()?.into(),
                mime_type: self.mime_type.ok_or_else(|| missing("MIME type"))?,
                uri: self.uri,
            },
            "audio" => PromptContent::Audio {
                data: payload()?.into(),
                mime_type: self.mime_type.ok_or_else(|| missing("MIME type"))?,
            },
            "resource" => {
                let bytes = payload()?;
                let body = if self.resource.as_deref() == Some("text") {
                    ResourceBody::Text(
                        String::from_utf8(bytes).map_err(|_| block_corrupt("a text resource not UTF-8"))?,
                    )
                } else {
                    ResourceBody::Blob(bytes.into())
                };
                PromptContent::Resource {
                    uri: self.uri.ok_or_else(|| missing("uri"))?,
                    mime_type: self.mime_type,
                    body,
                }
            }
            other => return Err(block_corrupt(format!("unknown kind {other:?}"))),
        })
    }
}

/// An entry's row (see `entry_columns`).
struct Stored {
    seq: i64,
    kind: String,
    reference: Option<String>,
    role: Option<String>,
    text: Option<String>,
    content: Option<String>,
    at: i64,
    updated_at: i64,
    body_bytes: Option<i64>,
    body_content: Option<String>,
    body_raw_input: Option<String>,
}

/// What a transcript has besides its entries.
struct Head {
    summary: SessionSummary,
    system_prompt: Option<String>,
    start: Option<StartSteps>,
    config_options: Vec<ConfigOption>,
    commands: Vec<Command>,
    usage: Option<Usage>,
}

/// The summary's columns, then the system prompt and the latest the agent told
/// (`sql::TRANSCRIPT_SESSION`).
fn head_from(row: &Row<'_>) -> Result<Head> {
    let summary = summary_from(row)?;
    let system_prompt: Option<String> = row.get(23)?;
    let config_options: Option<String> = row.get(24)?;
    let commands: Option<String> = row.get(25)?;
    let (used, size): (Option<i64>, Option<i64>) = (row.get(26)?, row.get(27)?);
    let (amount, currency): (Option<f64>, Option<String>) = (row.get(28)?, row.get(29)?);
    let start: Option<String> = row.get(30)?;
    Ok(Head {
        summary,
        system_prompt,
        start: start
            .map(|steps| from_json(&steps, "sessions.start_steps"))
            .transpose()?,
        config_options: config_options
            .map(|options| from_json(&options, "sessions.config_options"))
            .transpose()?
            .unwrap_or_default(),
        commands: commands
            .map(|commands| from_json(&commands, "sessions.commands"))
            .transpose()?
            .unwrap_or_default(),
        usage: used.zip(size).map(|(used, size)| Usage {
            used: u64::try_from(used).unwrap_or(0),
            size: u64::try_from(size).unwrap_or(0),
            cost: amount.zip(currency).map(|(amount, currency)| Cost { amount, currency }),
        }),
    })
}

fn summary_from(row: &Row<'_>) -> Result<SessionSummary> {
    let directories: String = row.get(4)?;
    let directories: Vec<PathBuf> = from_json(&directories, "sessions.additional_directories")?;
    let about_kind: Option<String> = row.get(5)?;
    let about: Option<String> = row.get(6)?;
    let about = match (about_kind.as_deref(), about) {
        (Some("item"), Some(key)) => Some(SessionAbout::Item(parse::<ItemKey>(&key, "sessions.about")?)),
        (None, None) => None,
        (kind, _) => {
            return Err(Error::Corrupt {
                column: "sessions.about_kind",
                reason: format!("{kind:?}"),
            });
        }
    };
    let sent: Option<String> = row.get(14)?;
    let status: String = row.get(15)?;
    Ok(SessionSummary {
        key: SessionKey(row.get(0)?),
        agent: row.get(1)?,
        agent_session: SessionId(row.get(2)?),
        folder: PathBuf::from(row.get::<_, String>(3)?),
        additional_directories: directories,
        about,
        title: row.get(7)?,
        agent_title: row.get(8)?,
        created_at: Timestamp(row.get(9)?),
        updated_at: Timestamp(row.get(10)?),
        last_message_at: row.get::<_, Option<i64>>(11)?.map(Timestamp),
        done_at: row.get::<_, Option<i64>>(12)?.map(Timestamp),
        unread: row.get(13)?,
        system_prompt_sent: sent
            .map(|sent| parse::<SystemPromptSent>(&sent, "sessions.system_prompt_sent"))
            .transpose()?,
        status: parse::<SessionStatus>(&status, "sessions.status")?,
        parent: row.get::<_, Option<i64>>(16)?.map(SessionKey),
        subagent: subagent_from(row)?,
        background: row
            .get::<_, Option<String>>(21)?
            .map(|listed| from_json(&listed, "sessions.background"))
            .transpose()?,
        linked: linked_from(row.get::<_, Option<String>>(22)?.as_deref())?,
    })
}

/// The items linked to a session, from the summary's last column (a line each: its position, a
/// tab, its key): those it was started with first, in their order, then the others by item.
fn linked_from(listed: Option<&str>) -> Result<Vec<ItemKey>> {
    let mut linked: Vec<(Option<i64>, &str)> = listed
        .map_or_else(Vec::new, |listed| listed.lines().collect())
        .into_iter()
        .map(|line| {
            let (position, key) = line.split_once('\t').unwrap_or(("", line));
            (position.parse().ok(), key)
        })
        .collect();
    linked.sort_unstable_by_key(|&(position, key)| (position.is_none(), position, key));
    linked
        .into_iter()
        .map(|(_, key)| parse::<ItemKey>(key, "session_links.item"))
        .collect()
}

/// What a sub-agent's parent says about it (columns 16 to 20 of `summary_columns`); `None` for a
/// session without a parent.
fn subagent_from(row: &Row<'_>) -> Result<Option<Subagent>> {
    if row.get::<_, Option<i64>>(16)?.is_none() {
        return Ok(None);
    }
    let state: Option<String> = row.get(20)?;
    Ok(Some(Subagent {
        title: row.get(17)?,
        description: row.get(18)?,
        capabilities: SubagentCapabilities {
            cancel: row.get::<_, Option<bool>>(19)?.unwrap_or(false),
        },
        state: state
            .map(|state| from_json(&state, "sessions.subagent_state"))
            .transpose()?,
    }))
}
