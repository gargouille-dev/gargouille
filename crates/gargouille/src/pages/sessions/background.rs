//! A session's background work, on its strip just above the composer: folded by default, one
//! line saying what runs ("2 running · 1 failed"), open, a row a task with Stop and its output.
//! Drawn from the session's shared [`SessionModel`]; every action goes through the engine.
//!
//! A terminal's output is read only when the user opens it (`engine.terminal_output`), again when
//! more arrives while it is open (a first read that failed says why, and is read again when the
//! user asks), and shown as text: its control sequences are dropped, never
//! interpreted, and only its last [`OUTPUT_LINES`] lines (of its last [`OUTPUT_SHOWN`] bytes) are
//! drawn, so that the strip leaves the conversation its room.

use std::collections::HashMap;
use std::sync::Arc;

use gargouille_engine::Engine;
use gargouille_model::agent::{BackgroundWork, Entry, ExitStatus, Terminal, ToolCall, ToolStatus, TranscriptEntry};
use gargouille_ui::{
    Alert, AlertVariant, BackgroundTask, BackgroundTasks, Button, ButtonVariant, Label, LineStatus, Markdown,
    tokens::{ControlSize, Space},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, ElementId, Entity, Role, SharedString, Subscription, Task, TestSupportExt as _, Window, div,
};

use super::problem_alert;
use crate::state::{SessionModel, explain};
use crate::text;

/// The most of a terminal's output drawn, in bytes of text: its end.
pub(crate) const OUTPUT_SHOWN: usize = 16 * 1024;

/// The most lines of a terminal's output drawn above the composer: its end.
pub(crate) const OUTPUT_LINES: usize = 12;

/// A terminal whose output the user opened.
struct Output {
    /// What it was read at: the terminal's bytes kept and dropped then.
    read_at: Option<(u64, u64)>,
    /// The output as shown; `None` until read.
    text: Option<SharedString>,
    /// Why it could not be read, before it ever was; read again only when the user asks.
    failed: Option<SharedString>,
    /// The read on its way.
    reading: Option<Task<()>>,
}

/// What an opened terminal's output shows.
#[derive(Debug, PartialEq)]
enum OutputShown<'a> {
    /// Its first read is on its way.
    Reading,
    /// Its first read failed: why.
    Failed(&'a SharedString),
    /// Its text, as last read.
    Text(&'a SharedString),
}

impl Output {
    /// An output opened, not read yet.
    fn new() -> Self {
        Self {
            read_at: None,
            text: None,
            failed: None,
            reading: None,
        }
    }

    /// Takes what a read at `at` (the terminal's bytes kept and dropped then) brought; what the
    /// panel says of it: a read that failed after one that worked (its text stays). A first read
    /// that failed is said under the terminal, until the user reads it again.
    fn read(&mut self, at: (u64, u64), read: gargouille_engine::Result<Option<Vec<u8>>>) -> Option<SharedString> {
        self.reading = None;
        self.read_at = Some(at);
        match read {
            Ok(bytes) => {
                let (shown, cut) = shown_output(&bytes.unwrap_or_default(), OUTPUT_SHOWN);
                let (shown, fewer) = last_lines(&shown, OUTPUT_LINES);
                self.text = Some(code_block(shown, cut || fewer || at.1 > 0).into());
                self.failed = None;
                None
            }
            Err(error) if self.text.is_none() => {
                self.failed = Some(explain(&error));
                None
            }
            Err(error) => Some(explain(&error)),
        }
    }

    /// What it shows.
    fn shown(&self) -> OutputShown<'_> {
        match (&self.text, &self.failed) {
            (Some(text), _) => OutputShown::Text(text),
            (None, Some(failed)) if self.reading.is_none() => OutputShown::Failed(failed),
            (None, _) => OutputShown::Reading,
        }
    }
}

/// The background work of one open session.
pub struct SessionBackground {
    engine: Arc<Engine>,
    model: Entity<SessionModel>,
    /// Whether its strip is open: folded until the user opens it.
    open: bool,
    /// The terminals whose output is open, by entry.
    outputs: HashMap<i64, Output>,
    /// The cancels on their way, by what they cancel.
    cancelling: HashMap<String, Task<()>>,
    error: Option<SharedString>,
    _model: Subscription,
}

impl std::fmt::Debug for SessionBackground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionBackground")
            .field("open", &self.open)
            .field("outputs", &self.outputs.len())
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// One piece of work as its row shows it.
struct Shown {
    task: BackgroundTask,
    status: LineStatus,
    /// Its output, when open.
    output: Option<AnyElement>,
}

impl SessionBackground {
    /// The background work of `model`'s session.
    pub fn new(engine: Arc<Engine>, model: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |background, _, cx| background.model_changed(cx));
        Self {
            engine,
            model,
            open: false,
            outputs: HashMap::new(),
            cancelling: HashMap::new(),
            error: None,
            _model: observe,
        }
    }

    /// How many terminals' outputs are open.
    #[must_use]
    pub fn outputs_open(&self) -> usize {
        self.outputs.len()
    }

    /// Opens or folds its strip.
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        cx.notify();
    }

    /// The session changed: open outputs that grew are read again, those of terminals no longer
    /// listed let go.
    fn model_changed(&mut self, cx: &mut Context<Self>) {
        let open: Vec<i64> = self.outputs.keys().copied().collect();
        for seq in open {
            let Some(terminal) = self.terminal(seq, cx) else {
                // No longer listed: nothing more to show, nor to keep.
                self.outputs.remove(&seq);
                continue;
            };
            let now = (terminal.output_bytes, terminal.output_dropped);
            let output = self.outputs.get(&seq);
            if output.is_some_and(|output| output.read_at != Some(now) && output.reading.is_none()) {
                self.read_output(seq, now, cx);
            }
        }
        cx.notify();
    }

    /// The terminal at entry `seq`, as last read, while the background list names it.
    fn terminal(&self, seq: i64, cx: &Context<Self>) -> Option<Terminal> {
        self.model
            .read(cx)
            .background_entries()
            .iter()
            .find(|entry| entry.seq == seq)
            .and_then(|entry| match &entry.entry {
                Entry::Terminal(terminal) => Some(terminal.clone()),
                _ => None,
            })
    }

    /// Shows the output of the terminal at entry `seq`, or hides it.
    pub fn toggle_output(&mut self, seq: i64, cx: &mut Context<Self>) {
        if self.outputs.remove(&seq).is_some() {
            cx.notify();
            return;
        }
        let Some(terminal) = self.terminal(seq, cx) else {
            return;
        };
        self.outputs.insert(seq, Output::new());
        self.read_output(seq, (terminal.output_bytes, terminal.output_dropped), cx);
        cx.notify();
    }

    /// Reads again the output of the terminal at entry `seq`, whose first read failed.
    pub fn retry_output(&mut self, seq: i64, cx: &mut Context<Self>) {
        let Some(terminal) = self.terminal(seq, cx) else {
            return;
        };
        if self.outputs.get(&seq).is_some_and(|output| output.reading.is_none()) {
            self.read_output(seq, (terminal.output_bytes, terminal.output_dropped), cx);
            cx.notify();
        }
    }

    /// Reads the output of the terminal at entry `seq`, which had `at` bytes kept and dropped.
    fn read_output(&mut self, seq: i64, at: (u64, u64), cx: &mut Context<Self>) {
        let key = self.model.read(cx).key();
        let read = self.engine.terminal_output(key, seq);
        let task = cx.spawn(async move |background, cx| {
            let read = read.await;
            let _ = background.update(cx, |background, cx| {
                let Some(output) = background.outputs.get_mut(&seq) else {
                    return;
                };
                if let Some(error) = output.read(at, read) {
                    background.error = Some(error);
                }
                // More may have arrived meanwhile.
                background.model_changed(cx);
            });
        });
        if let Some(output) = self.outputs.get_mut(&seq) {
            output.reading = Some(task);
        }
    }

    /// Cancels background work `what` with `call`; what refused it is said.
    fn cancelling(&mut self, what: String, call: gargouille_engine::Handle<()>, cx: &mut Context<Self>) {
        self.error = None;
        let key = what.clone();
        let task = cx.spawn(async move |background, cx| {
            let outcome = call.await;
            let _ = background.update(cx, |background, cx| {
                background.cancelling.remove(&key);
                if let Err(error) = outcome {
                    background.error = Some(explain(&error));
                }
                cx.notify();
            });
        });
        self.cancelling.insert(what, task);
        cx.notify();
    }

    /// Cancels tool call `id` of the session on its own; once, while its cancel is on its way.
    pub fn cancel_tool_call(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.cancelling.contains_key(&format!("tool:{id}")) {
            return;
        }
        let key = self.model.read(cx).key();
        let call = self.engine.cancel_tool_call(key, id.to_owned());
        self.cancelling(format!("tool:{id}"), call, cx);
    }

    /// Stops terminal `id` of the session; once, while its cancel is on its way.
    pub fn cancel_terminal(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.cancelling.contains_key(&format!("terminal:{id}")) {
            return;
        }
        let key = self.model.read(cx).key();
        let call = self.engine.cancel_terminal(key, id.to_owned());
        self.cancelling(format!("terminal:{id}"), call, cx);
    }

    /// One piece of background work: what it is, where it stands, and what may be done to it;
    /// nothing for a sub-agent.
    fn shown(&self, index: usize, work: &BackgroundWork, cx: &mut Context<Self>) -> Option<Shown> {
        let model = self.model.read(cx);
        let entry = |is: &dyn Fn(&Entry) -> bool| -> Option<TranscriptEntry> {
            model
                .background_entries()
                .iter()
                .find(|entry| is(&entry.entry))
                .cloned()
        };
        Some(match work {
            BackgroundWork::ToolCall(id) => {
                let call = entry(&|entry| matches!(entry, Entry::ToolCall(call) if &call.id == id))
                    .and_then(|entry| match entry.entry {
                        Entry::ToolCall(call) => Some(call),
                        _ => None,
                    })
                    .unwrap_or_else(|| ToolCall {
                        id: id.clone(),
                        ..ToolCall::default()
                    });
                let stopping = self.cancelling.contains_key(&format!("tool:{}", call.id));
                Self::tool_call(&call, stopping, cx)
            }
            BackgroundWork::Terminal(id) => {
                let found = entry(&|entry| matches!(entry, Entry::Terminal(terminal) if &terminal.id == id));
                match found {
                    Some(TranscriptEntry {
                        seq,
                        entry: Entry::Terminal(terminal),
                        ..
                    }) => self.terminal_row(seq, &terminal, cx),
                    _ => Shown {
                        task: BackgroundTask::new(
                            ElementId::Name(format!("background-terminal-{id}").into()),
                            id.clone(),
                            LineStatus::Running,
                        ),
                        status: LineStatus::Running,
                        output: None,
                    },
                }
            }
            // On their own card (`SessionSubagents`).
            BackgroundWork::Subagent(_) => return None,
            BackgroundWork::Other { kind, .. } => Shown {
                task: BackgroundTask::new(
                    ("background-other", index),
                    rust_i18n::t!("session.background.other", kind = kind).into_owned(),
                    LineStatus::Running,
                )
                .detail(text("session.background.other_detail")),
                status: LineStatus::Running,
                output: None,
            },
        })
    }

    /// Tool call `call`'s row; `stopping` while its cancel is on its way.
    fn tool_call(call: &ToolCall, stopping: bool, cx: &mut Context<Self>) -> Shown {
        let id = format!("background-tool-{}", call.id);
        let title: SharedString = call.title.clone().unwrap_or_else(|| call.id.clone()).into();
        let (status, said) = match call.status {
            Some(ToolStatus::Pending) => (LineStatus::Pending, Some("session.background.pending")),
            Some(ToolStatus::Paused) => (LineStatus::Paused, Some("session.background.paused")),
            Some(ToolStatus::Completed) => (LineStatus::Done, Some("session.background.completed")),
            Some(ToolStatus::Failed) => (LineStatus::Failed, Some("session.background.failed")),
            Some(ToolStatus::Cancelled) => (LineStatus::Cancelled, Some("session.background.cancelled")),
            Some(ToolStatus::InProgress) | None => (LineStatus::Running, None),
        };
        let ended = call.status.is_some_and(ToolStatus::is_final);
        let cancel = !ended && call.capabilities.is_some_and(|capabilities| capabilities.cancel);
        // A row offers Stop only while it runs: work not ended that may be stopped (pending,
        // paused) is shown running, its detail saying where it stands.
        let status = if cancel { LineStatus::Running } else { status };
        let mut task = BackgroundTask::new(ElementId::Name(id.into()), title, status);
        if let Some(said) = said {
            task = task.detail(text(said));
        }
        if cancel {
            let call_id = call.id.clone();
            task = task.on_stop(
                text("session.background.stop"),
                cx.listener(move |background, _, _, cx| background.cancel_tool_call(&call_id, cx)),
            );
            if stopping {
                task = task.stopping(text("session.background.stopping"));
            }
        }
        Shown {
            task,
            status,
            output: None,
        }
    }

    fn terminal_row(&self, seq: i64, terminal: &Terminal, cx: &mut Context<Self>) -> Shown {
        let id = format!("background-terminal-{}", terminal.id);
        let element = |part: &'static str| ElementId::from((ElementId::Name(id.clone().into()), part));
        let title: SharedString = terminal.command.clone().unwrap_or_else(|| terminal.id.clone()).into();
        let status = match &terminal.exit {
            None => LineStatus::Running,
            Some(ExitStatus {
                code: Some(0),
                signal: None,
            }) => LineStatus::Done,
            Some(ExitStatus { signal: Some(_), .. }) => LineStatus::Cancelled,
            Some(_) => LineStatus::Failed,
        };
        let cancel = terminal.exit.is_none() && terminal.capabilities.cancel;
        let mut task = BackgroundTask::new(ElementId::Name(id.clone().into()), title.clone(), status).on_output(
            text(if self.outputs.contains_key(&seq) {
                "session.background.hide_output"
            } else {
                "session.background.show_output"
            }),
            cx.listener(move |background, _, _, cx| background.toggle_output(seq, cx)),
        );
        if let Some(exit) = &terminal.exit {
            task = task.detail(exit_said(exit));
        }
        if cancel {
            let terminal_id = terminal.id.clone();
            task = task.on_stop(
                text("session.background.stop"),
                cx.listener(move |background, _, _, cx| background.cancel_terminal(&terminal_id, cx)),
            );
            if self.cancelling.contains_key(&format!("terminal:{}", terminal.id)) {
                task = task.stopping(text("session.background.stopping"));
            }
        }
        let output = self.outputs.get(&seq).map(|output| {
            let said = rust_i18n::t!("session.background.output", title = title).into_owned();
            let body = match output.shown() {
                OutputShown::Text(shown) => div()
                    .id(element("text"))
                    .test_support()
                    .role(Role::Log)
                    .aria_label(said.clone())
                    .child(Markdown::new(element("markdown"), shown.clone()))
                    .into_any_element(),
                OutputShown::Failed(failed) => div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(Space::Xxs)
                    .child(
                        // Found by its id and named by its words: the design system's alert is neither.
                        div()
                            .id(element("failed"))
                            .test_support()
                            .role(Role::Alert)
                            .aria_label(failed.clone())
                            .w_full()
                            .child(Alert::new(element("alert"), AlertVariant::Destructive, failed.clone())),
                    )
                    .child(
                        Button::new(element("retry"), text("session.background.read_again"))
                            .variant(ButtonVariant::Outline)
                            .size(ControlSize::Sm)
                            .on_click(cx.listener(move |background, _, _, cx| background.retry_output(seq, cx))),
                    )
                    .into_any_element(),
                OutputShown::Reading => Label::secondary(text("session.background.reading"))
                    .id(element("reading"))
                    .into_any_element(),
            };
            div()
                .flex()
                .flex_col()
                .gap(Space::Xxs)
                .child(Label::secondary(said).id(element("title")))
                .child(body)
                .into_any_element()
        });
        Shown { task, status, output }
    }
}

/// Where the work stands, in a few words: "2 running · 1 failed".
fn summary(statuses: &[LineStatus]) -> String {
    let count = |of: &[LineStatus]| statuses.iter().filter(|status| of.contains(status)).count();
    [
        (
            "session.background.summary.running",
            count(&[LineStatus::Running, LineStatus::Paused, LineStatus::Pending]),
        ),
        ("session.background.summary.failed", count(&[LineStatus::Failed])),
        (
            "session.background.summary.ended",
            count(&[LineStatus::Done, LineStatus::Cancelled]),
        ),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(key, count)| rust_i18n::t!(key, count = count).into_owned())
    .collect::<Vec<_>>()
    .join(" · ")
}

impl Render for SessionBackground {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Not reported, or nothing runs: nothing is said.
        let listed = self
            .model
            .read(cx)
            .background()
            .map_or_else(Vec::new, <[BackgroundWork]>::to_vec);
        let shown: Vec<Shown> = listed
            .iter()
            .enumerate()
            .filter_map(|(index, work)| self.shown(index, work, cx))
            .collect();
        let nothing = shown.is_empty();
        let statuses: Vec<LineStatus> = shown.iter().map(|shown| shown.status).collect();
        let mut strip = BackgroundTasks::new("session-background", text("session.background"))
            .summary(summary(&statuses))
            .open(self.open)
            .on_toggle(cx.listener(|background, open: &bool, _, cx| background.set_open(*open, cx)));
        let mut outputs = Vec::new();
        for shown in shown {
            strip = strip.task(shown.task);
            outputs.extend(shown.output);
        }
        if nothing && self.error.is_none() {
            // Nothing to say: no room taken either (no gap above the composer).
            return gpui_kit::Empty.into_any_element();
        }
        let open = self.open;
        div()
            .flex()
            .flex_col()
            .gap(Space::Xs)
            .when(!nothing, |column| {
                column.child(strip).when(open, |column| column.children(outputs))
            })
            .children(
                self.error
                    .clone()
                    .map(|error| problem_alert("session-background-problem", error)),
            )
            .into_any_element()
    }
}

/// How a terminal's process ended, in words.
pub(crate) fn exit_said(exit: &ExitStatus) -> SharedString {
    match (&exit.signal, exit.code) {
        (Some(signal), _) => rust_i18n::t!("session.background.signalled", signal = signal),
        (None, Some(code)) => rust_i18n::t!("session.background.exited", code = code),
        (None, None) => text("session.background.ended").to_string().into(),
    }
    .into_owned()
    .into()
}

/// A terminal's output as text: decoded (bytes that are not UTF-8 replaced), its control
/// sequences dropped (colours, cursor moves, titles: never interpreted), a carriage return
/// starting a line, other control characters but tabs dropped; then only its last `limit` bytes,
/// from a line's start (the end of its last line when that line alone is longer). Whether its
/// start was cut.
pub(crate) fn shown_output(bytes: &[u8], limit: usize) -> (String, bool) {
    let decoded = String::from_utf8_lossy(bytes);
    let mut shown = String::with_capacity(decoded.len().min(limit * 2));
    let mut chars = decoded.chars().peekable();
    while let Some(char) = chars.next() {
        match char {
            '\u{1b}' => skip_escape(&mut chars),
            // C1's control sequence introducer.
            '\u{9b}' => skip_parameters(&mut chars),
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    shown.push('\n');
                }
            }
            '\n' | '\t' => shown.push(char),
            char if char.is_control() => {}
            char => shown.push(char),
        }
    }
    if shown.len() <= limit {
        return (shown, false);
    }
    let mut start = shown.len() - limit;
    while !shown.is_char_boundary(start) {
        start += 1;
    }
    // From the next line's start, when there is one with something on it: else the end of a
    // line longer than the limit.
    if let Some(line) = shown[start..].find('\n')
        && !shown[start + line + 1..].trim_end_matches('\n').is_empty()
    {
        start += line + 1;
    }
    (shown[start..].to_owned(), true)
}

/// The last `count` lines of `shown` (a line break ending it ends its last line); whether some
/// were left out.
fn last_lines(shown: &str, count: usize) -> (&str, bool) {
    let body = shown.trim_end_matches('\n');
    match body.rmatch_indices('\n').nth(count.saturating_sub(1)) {
        Some((at, _)) if count > 0 => (&shown[at + 1..], true),
        _ => (shown, false),
    }
}

/// Skips an escape sequence after its ESC: a CSI's parameters and final byte, an OSC, DCS, SOS,
/// PM or APC string up to its terminator, or the one character of a two-character sequence.
fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        Some('[') => skip_parameters(chars),
        Some(']' | 'P' | 'X' | '^' | '_') => {
            // Up to BEL or ST (ESC \).
            while let Some(char) = chars.next() {
                if char == '\u{7}' || char == '\u{9c}' {
                    break;
                }
                if char == '\u{1b}' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
        }
        // Intermediate bytes, then the final one: `ESC ( B`.
        Some(' '..='/') => {
            for char in chars.by_ref() {
                if !(' '..='/').contains(&char) {
                    break;
                }
            }
        }
        _ => {}
    }
}

/// Skips a control sequence's parameters and intermediate bytes, and its final byte.
fn skip_parameters(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for char in chars.by_ref() {
        if ('@'..='~').contains(&char) {
            break;
        }
        // Not a sequence after all: stop at what cannot be in one.
        if !(' '..='?').contains(&char) {
            break;
        }
    }
}

/// `shown` as a Markdown code block that nothing in it can end; `cut` says earlier output is
/// not shown.
fn code_block(shown: &str, cut: bool) -> String {
    let longest = shown.split(|char| char != '`').map(str::len).max().unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    let mut block = String::new();
    if cut {
        block.push('_');
        block.push_str(&text("session.background.earlier"));
        block.push_str("_\n\n");
    }
    block.push_str(&fence);
    block.push('\n');
    block.push_str(shown.trim_end_matches('\n'));
    block.push('\n');
    block.push_str(&fence);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_sequences_are_dropped_never_interpreted() {
        let output = "\u{1b}[1;31mred\u{1b}[0m plain\r\nnext\u{1b}]0;title\u{7}line\rover\u{1b}(Bend\u{8}\u{7}\ttab";
        let (shown, cut) = shown_output(output.as_bytes(), 1024);
        assert_eq!(shown, "red plain\nnextline\noverend\ttab");
        assert!(!cut);
        // A sequence split at the end, and bytes that are not UTF-8.
        let (shown, _) = shown_output(b"ok\x1b[3", 1024);
        assert_eq!(shown, "ok");
        let (shown, _) = shown_output(b"ok\xff!", 1024);
        assert_eq!(shown, "ok\u{fffd}!");
        // An OSC ended by ST.
        let (shown, _) = shown_output(b"a\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\b", 1024);
        assert_eq!(shown, "alinkb");
    }

    #[test]
    fn only_the_end_of_a_long_output_is_shown_from_a_lines_start() {
        let output = (0..100)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let (shown, cut) = shown_output(output.as_bytes(), 40);
        assert!(cut);
        assert!(shown.len() <= 40);
        assert!(shown.starts_with("line "));
        assert!(shown.ends_with("line 99\n"));
    }

    #[test]
    fn a_last_line_longer_than_the_limit_shows_its_end() {
        let line = "x".repeat(100);
        for (output, end) in [
            (format!("{line}\n"), format!("{}\n", "x".repeat(39))),
            (line.clone(), "x".repeat(40)),
            (format!("before\n{line}\n"), format!("{}\n", "x".repeat(39))),
            (format!("before\n{line}\n\n"), format!("{}\n\n", "x".repeat(38))),
        ] {
            let (shown, cut) = shown_output(output.as_bytes(), 40);
            assert!(cut, "{output:?}");
            assert_eq!(shown, end, "its end, not nothing: {output:?}");
        }
        // A line that fits after the cut: from its start.
        let (shown, cut) = shown_output(format!("{line}\nlast line\n").as_bytes(), 40);
        assert!(cut);
        assert_eq!(shown, "last line\n");
    }

    #[test]
    fn a_first_read_that_failed_says_why_until_read_again() {
        let mut output = Output::new();
        assert_eq!(output.shown(), OutputShown::Reading);
        let said = output.read((5, 0), Err(gargouille_engine::Error::Stopped));
        assert_eq!(said, None, "said under the terminal, not again in the panel");
        assert_ne!(
            output.shown(),
            OutputShown::Reading,
            "not read: never \"Reading\" forever"
        );
        assert_eq!(output.shown(), OutputShown::Failed(&"the engine stopped".into()));
        assert_eq!(
            output.read_at,
            Some((5, 0)),
            "the same bytes are not read again on their own"
        );
        assert!(output.reading.is_none());
        // Read again, it works: its text.
        let said = output.read((5, 0), Ok(Some(b"ready\n".to_vec())));
        assert_eq!(said, None);
        assert!(matches!(output.shown(), OutputShown::Text(text) if text.contains("ready")));
        // A later read that fails keeps the text, and the panel says why.
        let said = output.read((9, 0), Err(gargouille_engine::Error::Stopped));
        assert_eq!(said.as_deref(), Some("the engine stopped"));
        assert!(matches!(output.shown(), OutputShown::Text(text) if text.contains("ready")));
    }

    #[test]
    fn only_the_last_lines_are_drawn() {
        assert_eq!(last_lines("a\nb\nc\n", 2), ("b\nc\n", true));
        assert_eq!(last_lines("a\nb\nc", 2), ("b\nc", true));
        assert_eq!(last_lines("b\nc\n", 2), ("b\nc\n", false));
        assert_eq!(last_lines("c", 2), ("c", false));
    }

    #[test]
    fn output_cannot_end_its_code_block() {
        let block = code_block("a ``` b", false);
        assert!(block.starts_with("````\n"));
        assert!(block.ends_with("\n````"));
    }
}
