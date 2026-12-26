//! A change under review: its files side by side or in one column, threads and your pending
//! comments under their lines or their file's header, a box per file to mark it viewed and a
//! button to comment on it.

use std::collections::HashSet;
use std::rc::Rc;

use gargouille_model::{FileStatus, Side};
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::ThemeStyled as _;
use gpui_kit::component::diff::{
    Diff as KitDiff, DiffAnnotation, DiffEvent, DiffFile, DiffHoverHighlight, DiffLinePosition, DiffLineRange,
    DiffMode, DiffSide, DiffState,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, ElementId, Entity, FocusHandle, Focusable, Pixels, Rems, Role, SharedString,
    StyleRefinement, Subscription, TestSupportExt as _, Window, canvas, div, point,
};

use super::ReviewThread;
use super::child;
use super::thread::PointedAt;
use crate::tokens::{ControlSize, Space, Typography, TypographyExt as _};
use crate::{Button, ButtonVariant, Checkbox, IconName};

type ThreadBuilder = Rc<dyn Fn(&mut Window, &mut App) -> ReviewThread>;
type ViewedHandler = Rc<dyn Fn(&SharedString, bool, &mut Window, &mut App)>;
type CommentHandler = Rc<dyn Fn(&ReviewLines, &mut Window, &mut App)>;
type FileHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// The words of a [`ReviewDiff`], translated by its owner: those about a file are functions of
/// its path, so each language says them its own way. gpui-kit's own words in the diff (a file's
/// fold, its status) come from gpui-kit's locale.
#[derive(Clone)]
pub struct ReviewDiffLabels {
    /// The change's name: "Changes".
    pub changes: SharedString,
    /// A file's box marking it viewed: "Viewed".
    pub viewed: SharedString,
    /// The box read with its file, given its path: "Viewed tokio/src/lib.rs".
    pub viewed_file: Rc<dyn Fn(&str) -> SharedString>,
    /// A file's button commenting on it, read, given its path: "Comment on tokio/src/lib.rs".
    pub comment_file: Rc<dyn Fn(&str) -> SharedString>,
    /// The button's tooltip: "Comment on this file".
    pub comment_file_tooltip: SharedString,
}

impl std::fmt::Debug for ReviewDiffLabels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewDiffLabels")
            .field("changes", &self.changes)
            .field("viewed", &self.viewed)
            .finish_non_exhaustive()
    }
}

/// Where a thread is in a change under review: under a line ([`ReviewDiff::thread`]), or under a
/// file's header, on the whole file ([`ReviewDiff::file_thread`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewPlace {
    /// Under this line.
    Line(ReviewLine),
    /// Under the header of the file at this path.
    File(SharedString),
}

impl ReviewPlace {
    /// Its file's path.
    #[must_use]
    pub fn path(&self) -> &SharedString {
        match self {
            Self::Line(at) => &at.path,
            Self::File(path) => path,
        }
    }

    /// The room kept over a thread there, for it to be read: its file's header, and, under a line,
    /// that line and the space from it to the thread.
    fn room_over(&self) -> Rems {
        match self {
            Self::File(_) => header_room(),
            Self::Line(_) => header_room() + Typography::Mono.line_height() + Space::Md.rems() + Space::Sm.rems(),
        }
    }
}

/// The room a file's header takes, pinned at the pane's top over what scrolls: the small controls
/// it holds, gpui-kit's padding and its borders. gpui-kit doesn't give that height: to remove once
/// it scrolls to an annotation itself, <https://github.com/gargouille-dev/gargouille/issues/1104>.
fn header_room() -> Rems {
    ControlSize::Sm.height() + Space::Md.rems()
}

/// A line of a change under review: its file, its side, its number on that side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewLine {
    /// Its file's path, as its [`ReviewFile`] names it.
    pub path: SharedString,
    /// Before the change or after.
    pub side: Side,
    /// Its number on that side, from 1.
    pub line: u32,
}

impl ReviewLine {
    /// Line `line` of `path` on `side`.
    pub fn new(path: impl Into<SharedString>, side: Side, line: u32) -> Self {
        Self {
            path: path.into(),
            side,
            line,
        }
    }

    fn kit(&self) -> DiffLinePosition {
        DiffLinePosition::new(self.path.clone(), kit_side(self.side), self.line as usize)
    }
}

/// Lines of a change under review: in one file, from `start` on `side` to `end` on `end_side`.
/// Both sides are the same, but in one column a selection may start on a line removed and end
/// on a line added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewLines {
    /// Its file's path, as its [`ReviewFile`] names it.
    pub path: SharedString,
    /// The side of its first line.
    pub side: Side,
    /// Its first line's number.
    pub start: u32,
    /// The side of its last line.
    pub end_side: Side,
    /// Its last line's number.
    pub end: u32,
}

impl ReviewLines {
    /// Lines `start` to `end` of `path`, on `side`.
    pub fn new(path: impl Into<SharedString>, side: Side, start: u32, end: u32) -> Self {
        Self {
            path: path.into(),
            side,
            start,
            end_side: side,
            end,
        }
    }

    /// Ending on the other side: in one column, from a line removed to a line added.
    #[must_use]
    pub fn end_side(mut self, side: Side) -> Self {
        self.end_side = side;
        self
    }

    fn kit(&self) -> DiffLineRange {
        DiffLineRange::new(
            self.path.clone(),
            kit_side(self.side),
            self.start as usize,
            self.end as usize,
        )
        .with_end_side(kit_side(self.end_side))
    }

    fn from_kit(range: &DiffLineRange) -> Self {
        let line = |line: usize| u32::try_from(line).unwrap_or(u32::MAX);
        Self {
            path: range.path().clone(),
            side: side(range.side()),
            start: line(range.start()),
            end_side: side(range.end_side()),
            end: line(range.end()),
        }
    }
}

fn kit_side(side: Side) -> DiffSide {
    match side {
        Side::Old => DiffSide::Original,
        Side::New => DiffSide::Modified,
    }
}

fn side(side: DiffSide) -> Side {
    match side {
        DiffSide::Original => Side::Old,
        DiffSide::Modified => Side::New,
    }
}

/// A file of a change under review, as a forge gives it: its path, the path it had when it moved
/// or was copied, how it changed, and its patch; or, when the forge sent none (a binary file, one
/// too large), why its lines are not shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFile {
    /// Its path after the change (before it, when removed), `/`-separated.
    pub path: SharedString,
    /// Its path before the change, when it was renamed or copied.
    pub old_path: Option<SharedString>,
    /// How it changed.
    pub status: FileStatus,
    /// Its hunks (`@@ -1,3 +1,4 @@` and their lines), as forges give them; or its whole patch
    /// from `diff --git`, taken as is.
    pub patch: SharedString,
    /// Why its lines are not shown, in its owner's words, when the forge sent no patch: in place
    /// of its lines, under its header. [`ReviewFile::patch`] is not read then.
    pub not_shown: Option<SharedString>,
    /// The language its lines are highlighted as ("rust", "typescript"), when its path does not
    /// say: otherwise found from its path's extension or name.
    pub language: Option<SharedString>,
}

impl ReviewFile {
    /// `file`, changed as `status` says, with its hunks (or whole patch) `hunks`.
    pub fn new(file: impl Into<SharedString>, status: FileStatus, hunks: impl Into<SharedString>) -> Self {
        Self {
            path: file.into(),
            old_path: None,
            status,
            patch: hunks.into(),
            not_shown: None,
            language: None,
        }
    }

    /// Its lines highlighted as `language` ("rust", "typescript", gpui-kit's names), whatever its
    /// path says: a script without an extension, a file named oddly. A name gpui-kit has no
    /// grammar for draws the lines plain, and is logged at debug level.
    #[must_use]
    pub fn language(mut self, language: impl Into<SharedString>) -> Self {
        let language = language.into();
        if !has_grammar(&language) {
            tracing::debug!(language = %language, "no grammar for this language: its lines stay plain");
        }
        self.language = Some(language);
        self
    }

    /// `file`, changed as `status` says, without a patch (a binary file, one too large): its
    /// header, with `reason` ("Binary file, not shown") in place of its lines, alone (a file
    /// renamed or copied also shows its old path there). `reason` is not blank: without it,
    /// gpui-kit says the file has no changes.
    pub fn not_shown(file: impl Into<SharedString>, status: FileStatus, reason: impl Into<SharedString>) -> Self {
        Self {
            not_shown: Some(reason.into()),
            ..Self::new(file, status, "")
        }
    }

    /// The path it had before it was renamed or copied.
    #[must_use]
    pub fn old_path(mut self, path: impl Into<SharedString>) -> Self {
        self.old_path = Some(path.into());
        self
    }

    /// Its patch as `git diff` writes it: the hunks under the file's header.
    fn git_patch(&self) -> String {
        use std::fmt::Write as _;
        if self.not_shown.is_none() && self.patch.starts_with("diff --git ") {
            return self.patch.to_string();
        }
        let new = self.path.as_ref();
        let old = self.old_path.as_deref().unwrap_or(new);
        let mut patch = format!("diff --git {} {}\n", quoted("a/", old), quoted("b/", new));
        match self.status {
            FileStatus::Renamed if old != new => {
                let _ = write!(
                    patch,
                    "rename from {}\nrename to {}\n",
                    quoted("", old),
                    quoted("", new)
                );
            }
            FileStatus::Copied if old != new => {
                let _ = write!(patch, "copy from {}\ncopy to {}\n", quoted("", old), quoted("", new));
            }
            // A file without hunks (empty, binary) says how it changed in its mode lines; one
            // without a patch, in its lines' header below, which shows nothing.
            FileStatus::Added if self.not_shown.is_none() => patch.push_str("new file mode 100644\n"),
            FileStatus::Removed if self.not_shown.is_none() => patch.push_str("deleted file mode 100644\n"),
            _ => {}
        }
        let from = match self.status {
            FileStatus::Added => "/dev/null".to_owned(),
            _ => quoted("a/", old),
        };
        let to = match self.status {
            FileStatus::Removed => "/dev/null".to_owned(),
            _ => quoted("b/", new),
        };
        // Without a patch, the reason is the one line under the file's header: gpui-kit shows
        // such lines where the file's lines would be.
        if let Some(reason) = &self.not_shown {
            if matches!(self.status, FileStatus::Added | FileStatus::Removed) {
                let _ = write!(patch, "--- {from}\n+++ {to}\n");
            }
            if let Some(line) = notice_line(reason) {
                patch += &line;
                patch.push('\n');
            }
            return patch;
        }
        if self.patch.starts_with("@@") {
            let _ = write!(patch, "--- {from}\n+++ {to}\n");
        }
        // Its hunks, or what stands for them (`Binary files … differ`).
        patch += &self.patch;
        if !patch.ends_with('\n') {
            patch.push('\n');
        }
        patch
    }
}

/// What a patch's reader takes for more than a line of the file's header: a hunk, a file's
/// header, a source line, a binary file's mark, a rename, a copy, a mode.
const PATCH_WORDS: [&str; 9] = [
    "diff ",
    "Binary files ",
    "GIT binary patch",
    "rename ",
    "copy ",
    "new file mode ",
    "deleted file mode ",
    "old mode ",
    "new mode ",
];

/// `reason` as one line of a file's header, read as nothing else: its spaces and line breaks
/// made single spaces, and after a no-break space when it starts as a patch's reader reads
/// something else. Nothing when it is blank.
fn notice_line(reason: &str) -> Option<String> {
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return None;
    }
    let meaningful = line.starts_with(['+', '-', '\\', '@']) || PATCH_WORDS.iter().any(|word| line.starts_with(word));
    Some(if meaningful { format!("\u{a0}{line}") } else { line })
}

/// `prefix` and `path` as git writes a path in a patch's header: as is, or in double quotes with
/// C escapes when it holds a quote, a backslash or a control character.
fn quoted(prefix: &str, path: &str) -> String {
    use std::fmt::Write as _;
    if !path.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return format!("{prefix}{path}");
    }
    let mut quoted = String::from("\"");
    for c in prefix.chars().chain(path.chars()) {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            c if c.is_control() => {
                let mut bytes = [0u8; 4];
                for byte in c.encode_utf8(&mut bytes).bytes() {
                    let _ = write!(quoted, "\\{byte:03o}");
                }
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// The files of `files` gpui-kit's diff can read, each on its own: a hunk miscounted by its
/// header is recounted (`display::parse_patch`, #380), and a patch still refused is left out,
/// not the whole change with it.
/// Whether gpui-kit has a grammar for `language` in this build.
fn has_grammar(language: &str) -> bool {
    gpui_kit::component::highlighter::LanguageRegistry::singleton()
        .language(language)
        .is_some_and(|grammar| grammar.has_grammar())
}

fn parse(files: impl IntoIterator<Item = ReviewFile>) -> Vec<DiffFile> {
    files
        .into_iter()
        .flat_map(|file| {
            let parsed = crate::display::parse_patch(&file.git_patch());
            parsed.into_iter().map(move |parsed| match &file.language {
                Some(language) => parsed.with_language(language.clone()),
                None => parsed,
            })
        })
        .collect()
}

/// What a [`ReviewDiff`] shows, kept by its owner: the change's files, those folded, the lines
/// selected, where it is scrolled. Made from one patch per file ([`ReviewFile`]).
pub struct ReviewDiffState {
    diff: Entity<DiffState>,
    /// The thread brought into view, until the user takes over.
    wanted: Option<Wanted>,
    _diff: [Subscription; 3],
}

/// The thread a change was asked to bring into view.
struct Wanted {
    thread: ElementId,
    at: ReviewPlace,
    /// Whether the frame being drawn has a thread there, that one or another.
    drawn: bool,
}

impl ReviewDiffState {
    /// The change of `files`, in the order given.
    pub fn new(files: impl IntoIterator<Item = ReviewFile>, cx: &mut Context<Self>) -> Self {
        let files = parse(files);
        let diff = cx.new(|cx| DiffState::new(files, cx));
        let observed = cx.observe(&diff, |_, _, cx| cx.notify());
        // Only what the user does says so, their wheel and a header's fold: what is scrolled or
        // folded from here doesn't.
        let used = cx.subscribe(&diff, |this, _, event, _| match event {
            DiffEvent::Scrolled => this.release(),
            DiffEvent::FileCollapsed(path) => this.release_file(path),
            _ => {}
        });
        // Before the keys do anything: those that scroll the change are actions, which its elements
        // hear no key press of, and one that asks for a thread asks after this.
        let this = cx.entity().downgrade();
        let typed = cx.intercept_keystrokes(move |_, window, cx| {
            // It fails once the state is gone, which has nothing to release then.
            let _ = this.update(cx, |this, cx| {
                if this.wanted.is_some() && this.diff.read(cx).focus_handle(cx).contains_focused(window, cx) {
                    this.release();
                }
            });
        });
        Self {
            diff,
            wanted: None,
            _diff: [observed, used, typed],
        }
    }

    /// The change read again: `files` replace the files shown, from the top, or from the thread
    /// still asked for ([`ReviewDiffState::scroll_to_thread`]). Those folded stay folded.
    pub fn set_files(&mut self, files: impl IntoIterator<Item = ReviewFile>, cx: &mut Context<Self>) {
        let files = parse(files);
        self.diff.update(cx, |diff, cx| diff.set_files(files, cx));
        if let Some(at) = self.wanted.as_ref().map(|wanted| wanted.at.clone())
            && !self.scroll_to_place(&at, cx)
        {
            self.release();
        }
    }

    /// Folds the file at `path`, or unfolds it: a file marked viewed is folded.
    pub fn set_folded(&mut self, path: &str, folded: bool, cx: &mut Context<Self>) {
        if folded {
            self.release_file(path);
        }
        self.diff
            .update(cx, |diff, cx| diff.set_file_collapsed(path, folded, cx));
    }

    /// Folds the files marked viewed: as the review opens, so that what is left to read comes
    /// first.
    pub fn fold_viewed<'a>(&mut self, viewed: impl IntoIterator<Item = &'a str>, cx: &mut Context<Self>) {
        for path in viewed {
            self.set_folded(path, true, cx);
        }
    }

    /// Scrolls the header of the file at `path` towards the top (to the top, unless the files
    /// after it are too short to fill the rest) and gives the change the focus, as a file is
    /// opened from the [`FileTree`](super::FileTree): the arrows scroll on from that file, and
    /// Tab reaches its header's controls (its fold, comment and Viewed). Whether the change has
    /// the file; without it, nothing moves and the focus stays where it is.
    pub fn scroll_to_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.diff.read(cx).files().iter().any(|file| file.path() == path) {
            return false;
        }
        self.release();
        self.diff.update(cx, |diff, cx| diff.scroll_to_file(path, cx));
        window.focus(&self.diff.read(cx).focus_handle(cx), cx);
        true
    }

    /// Brings the thread `thread` (its [`ReviewThread`]'s id), which is at `at`, into view and gives
    /// the change the focus, as [`ReviewDiffState::scroll_to_file`] does: its file is unfolded, and
    /// so are the unchanged lines around its own. The whole thread shows, clear of its file's
    /// header; taller than the change's pane, it shows from its first line, or, when that leaves
    /// the comment pointed at ([`Comment::highlighted`](crate::Comment::highlighted)) out of view
    /// or cut, from that comment's first line.
    ///
    /// Whether the change has that place. Without it (a file not in the change, or whose lines are
    /// not shown; a line the patch doesn't have), nothing moves and the focus stays where it is: a
    /// thread whose line is gone is where its owner draws it, on its file
    /// ([`ReviewDiff::file_thread`]).
    ///
    /// It may be asked for before the change is first drawn, or before the thread is there: it
    /// comes as the thread does. It then stays in view while what is around it changes size or the
    /// files are read again, until the user scrolls, folds its file, presses a key or a mouse
    /// button in the change, or something else is asked for: from then on, nothing moves by itself.
    pub fn scroll_to_thread(
        &mut self,
        thread: impl Into<ElementId>,
        at: &ReviewPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.scroll_to_place(at, cx) {
            return false;
        }
        self.wanted = Some(Wanted {
            thread: thread.into(),
            at: at.clone(),
            drawn: false,
        });
        window.focus(&self.diff.read(cx).focus_handle(cx), cx);
        true
    }

    /// Scrolls `at` to the top, whatever folds it unfolded; whether the change has it.
    fn scroll_to_place(&self, at: &ReviewPlace, cx: &mut Context<Self>) -> bool {
        self.diff.update(cx, |diff, cx| match at {
            ReviewPlace::Line(at) => {
                let at = at.kit();
                let found = diff.has_line(&at);
                diff.scroll_to_line(at, cx);
                found
            }
            ReviewPlace::File(path) => {
                let found = diff.files().iter().any(|file| file.path() == path);
                diff.set_file_collapsed(path, false, cx);
                diff.scroll_to_file(path, cx);
                found
            }
        })
    }

    /// The user takes over, or something else is asked for: no thread moves the change any more.
    fn release(&mut self) {
        self.wanted = None;
    }

    /// The file at `path` is folded: a thread in it is no longer asked for.
    fn release_file(&mut self, path: &str) {
        if self.wanted.as_ref().is_some_and(|wanted| wanted.at.path() == path) {
            self.release();
        }
    }

    /// The thread `thread` of `at`, as it is drawn, is at `bounds` in the change's pane `pane`, its
    /// comment pointed at, if it draws one, at `pointed`. When it is the thread asked for, what has
    /// to show of it and is out of view is asked of the list drawing it, which scrolls there in the
    /// same frame.
    fn thread_drawn(
        &mut self,
        thread: &ElementId,
        at: &ReviewPlace,
        bounds: Bounds<Pixels>,
        pointed: Option<Bounds<Pixels>>,
        pane: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let Some(wanted) = self.wanted.as_mut().filter(|wanted| wanted.at == *at) else {
            return;
        };
        wanted.drawn = true;
        if wanted.thread != *thread {
            return;
        }
        let rem = window.rem_size();
        // Kept clear around the thread, and around a comment for its tint, which reaches as far.
        let around = Space::Sm.rems().to_pixels(rem);
        let start = bounds.top() - wanted.at.room_over().to_pixels(rem);
        // From its start, the thread shows down to there: a comment that ends further needs its own.
        let top = pointed
            .filter(|comment| comment.bottom() + around > start + pane.size.height)
            .map_or(start, |comment| comment.top() - around - header_room().to_pixels(rem));
        let bottom = (bounds.bottom() + around).min(top + pane.size.height);
        // Less than a pixel is the layout's rounding, not something out of view.
        let hidden = (pane.top() - top).max(bottom - pane.bottom());
        if f32::from(hidden) < 1. {
            return;
        }
        window.request_autoscroll(Bounds::from_corners(
            point(bounds.left(), top),
            point(bounds.right(), bottom),
        ));
        // The header pinned over the files was chosen for where the list was.
        self.draw_again(window);
    }

    /// Draws the change in the next frame too: gpui drops a notification made while it draws.
    fn draw_again(&self, window: &Window) {
        let diff = self.diff.entity_id();
        window.on_next_frame(move |_, cx| cx.notify(diff));
    }

    /// After the change was drawn, its threads at `places`. gpui-kit scrolls to a line counting the
    /// rows over it as one line tall until they are drawn: a tall one, a thread's, can leave the
    /// line under the pane. That row's height is known now, so asked again it is right. To remove
    /// once gpui-kit scrolls to an annotation itself,
    /// <https://github.com/gargouille-dev/gargouille/issues/1104>.
    ///
    /// It ends: only the few rows counted into the header's height over the line can be taller
    /// than counted, and each frame that leaves the line out measured one more of them. Once they
    /// are known the line comes right under the header, so a pane taller than both draws it, and
    /// its threads with it: they are in its own row, drawn whole however tall the line wraps, and
    /// even when it leaves them under the pane ([`ReviewDiffState::thread_drawn`] then brings the
    /// one asked for).
    fn change_drawn(&mut self, places: &[ReviewPlace], pane: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(wanted) = &mut self.wanted else {
            return;
        };
        let drawn = std::mem::take(&mut wanted.drawn);
        let at = wanted.at.clone();
        // In a lower pane the line may never be drawn, however often it is asked for.
        let has_room = pane.size.height > at.room_over().to_pixels(window.rem_size());
        if !drawn && has_room && places.contains(&at) {
            self.scroll_to_place(&at, cx);
            self.draw_again(window);
        }
    }

    /// The lines selected, if any: what C comments on.
    pub fn selected_lines(&self, cx: &App) -> Option<ReviewLines> {
        self.diff
            .read(cx)
            .selected_lines()
            .map(|range| ReviewLines::from_kit(&range))
    }

    /// Selects `lines`, or nothing.
    pub fn select_lines(&mut self, lines: Option<ReviewLines>, cx: &mut Context<Self>) {
        let range = lines.map(|lines| lines.kit());
        self.diff.update(cx, |diff, cx| diff.set_selected_lines(range, cx));
    }

    /// The runs of text of the line `line` (1-based, as the patch numbers that side) of the file
    /// at `path`, on `side`, that gpui-kit's highlighter gives a style of their own, each trimmed,
    /// in the language the file is highlighted as (its own or the one its path says): `pub`, `fn`
    /// and the rest for `pub fn new() {}` in a `.rs` file; a string or a comment comes whole;
    /// nothing for a file without a grammar. Only a line the change lists has runs: on the new
    /// side an added or unchanged line, on the old side a removed one. An unchanged line asked
    /// on the old side, or a line or file not in the change, has none, which is not "plain".
    ///
    /// The line is highlighted on its own, unlike the diff, which highlights a hunk side at once
    /// in the background and keeps what it paints inside gpui-kit: this shows the language,
    /// grammar and theme a line gets, not the painted result (#662).
    #[cfg(feature = "test-support")]
    pub fn highlighted_words(&self, path: &str, side: Side, line: u32, cx: &App) -> Vec<String> {
        let diff = self.diff.read(cx);
        let Some(file) = diff.files().iter().find(|file| file.path() == path) else {
            return Vec::new();
        };
        let Some(text) = file
            .source_lines()
            .find(|(at, _)| at.side() == kit_side(side) && at.line() == line as usize)
            .map(|(_, text)| text.to_string())
        else {
            return Vec::new();
        };
        let rope = gpui_kit::component::Rope::from(text.as_str());
        let mut highlighter = gpui_kit::component::highlighter::SyntaxHighlighter::new(&file.language());
        highlighter.update(None, &rope, None);
        let theme = gpui_kit::component::ActiveTheme::theme(cx).highlight_theme.clone();
        highlighter
            .styles(&(0..text.len()), &*theme)
            .into_iter()
            .filter(|(_, style)| *style != gpui_kit::HighlightStyle::default())
            .map(|(range, _)| text[range].trim().to_owned())
            .filter(|word| !word.is_empty())
            .collect()
    }
}

impl Focusable for ReviewDiffState {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.diff.read(cx).focus_handle(cx)
    }
}

impl std::fmt::Debug for ReviewDiffState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewDiffState").finish_non_exhaustive()
    }
}

/// A change under review: gpui-kit's diff in the app's tokens, filling its place. Under their
/// lines, the threads posted and your pending comments ([`ReviewThread`]), and under a file's
/// header those on the whole file; in each file's header, a button to comment on the file and a
/// box marking it viewed, which folds it (a forge folds a file marked viewed); beside the line
/// under the pointer, and at the end of the lines selected, a "+" to comment.
///
/// From the keyboard: the change is a tab stop whose arrows scroll and Shift+Up or Down select
/// lines; C comments on the lines selected. Its state, a [`ReviewDiffState`], is kept by its
/// owner, which folds the files already viewed when it first shows them
/// ([`ReviewDiffState::fold_viewed`]).
#[derive(IntoElement)]
pub struct ReviewDiff {
    id: ElementId,
    state: Entity<ReviewDiffState>,
    labels: ReviewDiffLabels,
    split: bool,
    wrap_lines: bool,
    threads: Vec<(ReviewPlace, ThreadBuilder)>,
    viewed: Rc<HashSet<SharedString>>,
    on_viewed: Option<ViewedHandler>,
    on_comment: Option<CommentHandler>,
    on_comment_file: Option<FileHandler>,
    style: StyleRefinement,
}

impl ReviewDiff {
    /// The change `state` holds, in one column, in the words of `labels`.
    pub fn new(id: impl Into<ElementId>, state: &Entity<ReviewDiffState>, labels: ReviewDiffLabels) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            labels,
            split: false,
            wrap_lines: false,
            threads: Vec::new(),
            viewed: Rc::default(),
            on_viewed: None,
            on_comment: None,
            on_comment_file: None,
            style: StyleRefinement::default(),
        }
    }

    /// The old and the new side by side, instead of one column.
    #[must_use]
    pub fn split(mut self, split: bool) -> Self {
        self.split = split;
        self
    }

    /// Long lines wrap at the column's width instead of being cut (scrolled sideways), in one
    /// column or side by side: a wrapped line keeps its number on its first line, and its
    /// gutter and its added or removed colour along all of them. The rows still come as they
    /// scroll into view, each as tall as it is drawn.
    #[must_use]
    pub fn wrap_lines(mut self, wrap: bool) -> Self {
        self.wrap_lines = wrap;
        self
    }

    /// A thread under the line `at`, drawn when visible; repeat for several.
    #[must_use]
    pub fn thread(mut self, at: ReviewLine, thread: impl Fn(&mut Window, &mut App) -> ReviewThread + 'static) -> Self {
        self.threads.push((ReviewPlace::Line(at), Rc::new(thread)));
        self
    }

    /// A thread on the whole file at `path`, under its header, before its first change; repeat
    /// for several.
    #[must_use]
    pub fn file_thread(
        mut self,
        path: impl Into<SharedString>,
        thread: impl Fn(&mut Window, &mut App) -> ReviewThread + 'static,
    ) -> Self {
        self.threads.push((ReviewPlace::File(path.into()), Rc::new(thread)));
        self
    }

    /// The files marked viewed, by path; with [`ReviewDiff::on_viewed`], each header has its box.
    #[must_use]
    pub fn viewed(mut self, paths: impl IntoIterator<Item = SharedString>) -> Self {
        self.viewed = Rc::new(paths.into_iter().collect());
        self
    }

    /// What marking a file viewed or not does, given its path and whether it is viewed now; the
    /// file folds as it is marked viewed and unfolds as it is unmarked.
    #[must_use]
    pub fn on_viewed(mut self, handler: impl Fn(&SharedString, bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_viewed = Some(Rc::new(handler));
        self
    }

    /// What commenting does, given the lines: the "+" beside a line, or C on the lines
    /// selected. Without it, no "+".
    #[must_use]
    pub fn on_comment(mut self, handler: impl Fn(&ReviewLines, &mut Window, &mut App) + 'static) -> Self {
        self.on_comment = Some(Rc::new(handler));
        self
    }

    /// What commenting on a whole file does, given its path: with it, each file's header has a
    /// button for it.
    #[must_use]
    pub fn on_comment_file(mut self, handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        self.on_comment_file = Some(Rc::new(handler));
        self
    }
}

impl Styled for ReviewDiff {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for ReviewDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewDiff")
            .field("id", &self.id)
            .field("threads", &self.threads.len())
            .finish_non_exhaustive()
    }
}

impl RenderOnce for ReviewDiff {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let review = self.state.clone();
        let state = review.read(cx).diff.clone();
        // gpui-kit's diff draws no focus: the ring is drawn around it, when the keyboard (Tab,
        // or a file opened from the tree) gave it the focus.
        let ring = state.read(cx).focus_handle(cx).is_focused(window) && window.last_input_was_keyboard();
        let mode = if self.split { DiffMode::Split } else { DiffMode::Unified };
        if state.read(cx).mode() != mode {
            state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        let id = self.id;
        let places: Rc<Vec<ReviewPlace>> = Rc::new(self.threads.iter().map(|(place, _)| place.clone()).collect());
        let threads: Rc<Vec<ThreadBuilder>> = Rc::new(self.threads.iter().map(|(_, thread)| thread.clone()).collect());
        let annotations = self.threads.into_iter().enumerate().map(|(index, (place, _))| {
            let id = ElementId::named_usize("thread", index);
            match place {
                ReviewPlace::Line(at) => DiffAnnotation::line(id, at.kit()),
                ReviewPlace::File(path) => DiffAnnotation::file(id, path),
            }
        });
        let (drawing, drawn_at) = (review.clone(), places.clone());
        let mut diff = KitDiff::new(&state)
            .code_font(cx)
            .hover_highlight(DiffHoverHighlight::Both)
            .soft_wrap(self.wrap_lines)
            .annotations(annotations)
            .render_annotation(move |annotation, window, cx| {
                let index = match annotation.id() {
                    ElementId::NamedInteger(_, index) => usize::try_from(index.to_owned()).ok(),
                    _ => None,
                };
                index
                    .and_then(|index| threads.get(index).zip(drawn_at.get(index)))
                    .map_or_else(
                        || div().into_any_element(),
                        |(thread, at)| drawn_thread(thread(window, cx), at.clone(), drawing.clone()),
                    )
            });
        if self.on_viewed.is_some() || self.on_comment_file.is_some() {
            diff = diff.header_suffix(file_controls(
                id.clone(),
                review.clone(),
                self.labels.clone(),
                self.viewed,
                self.on_viewed,
                self.on_comment_file,
            ));
        }
        let keys = self.on_comment.clone().map(|handler| (handler, review.clone()));
        let pressed = review.clone();
        if let Some(on_comment) = self.on_comment {
            diff = diff.on_add_annotation(move |range, window, cx| {
                on_comment(&ReviewLines::from_kit(range), window, cx);
            });
        }
        div()
            .id(id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.labels.changes.clone())
            .when_some(keys, |wrapper, (handler, state)| {
                wrapper.aria_keyshortcuts("C").on_key_down(move |event, window, cx| {
                    let keystroke = &event.keystroke;
                    if keystroke.key != "c" || keystroke.modifiers.modified() || event.is_held {
                        return;
                    }
                    // The diff's own key: not a thread's, a header's or a reply's in it.
                    if !Focusable::focus_handle(state.read(cx), cx).is_focused(window) {
                        return;
                    }
                    if let Some(lines) = state.read(cx).selected_lines(cx) {
                        cx.stop_propagation();
                        handler(&lines, window, cx);
                    }
                })
            })
            .capture_any_mouse_down(move |_, _, cx| pressed.update(cx, |state, _| state.release()))
            .size_full()
            .child(diff)
            // Placed after the change, once its rows are.
            .child(
                canvas(
                    move |pane, window, cx| {
                        review.update(cx, |state, cx| state.change_drawn(&places, pane, window, cx));
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when(ring, |wrapper| wrapper.focus_ring_style(window, cx))
            .refine_style(&self.style)
    }
}

/// The controls at the end of each file's header: a button to comment on the whole file, then the
/// box marking it viewed, each when it does something.
fn file_controls(
    id: ElementId,
    state: Entity<ReviewDiffState>,
    labels: ReviewDiffLabels,
    viewed: Rc<HashSet<SharedString>>,
    on_viewed: Option<ViewedHandler>,
    on_file: Option<FileHandler>,
) -> impl Fn(&DiffFile, &mut Window, &mut App) -> gpui_kit::Div + 'static {
    move |file, _, _| {
        let path = file.path().clone();
        let comment = on_file.clone().map(|handler| {
            let path = path.clone();
            Button::icon(
                child(&id, format!("comment-{path}")),
                IconName::MessageSquarePlus,
                (labels.comment_file)(&path),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .tooltip(labels.comment_file_tooltip.clone())
            .on_click(move |_, window, cx| handler(&path, window, cx))
        });
        let viewed = on_viewed.clone().map(|on_viewed| {
            let (state, path) = (state.clone(), path.clone());
            Checkbox::new(child(&id, format!("viewed-{path}")), labels.viewed.clone())
                .accessible_label((labels.viewed_file)(&path))
                .size(ControlSize::Sm)
                .checked(viewed.contains(&path))
                .on_change(move |viewed, window, cx| {
                    state.update(cx, |state, cx| state.set_folded(&path, *viewed, cx));
                    on_viewed(&path, *viewed, window, cx);
                })
        });
        div()
            .flex()
            .items_center()
            .gap(Space::Sm)
            .children(comment)
            .children(viewed)
    }
}

/// `thread`, at `at`, as the change draws it: laid out and drawn as alone, it says where it is to `state`.
fn drawn_thread(thread: ReviewThread, at: ReviewPlace, state: Entity<ReviewDiffState>) -> AnyElement {
    let id = thread.id().clone();
    let pointed = PointedAt::default();
    div()
        .child(thread.pointed_at(pointed.clone()))
        // Placed after the thread, once its comments are.
        .child(
            canvas(
                move |bounds, window, cx| {
                    // The list drawing the thread cuts it to the pane.
                    let pane = window.content_mask().bounds;
                    state.update(cx, |state, _| {
                        state.thread_drawn(&id, &at, bounds, pointed.get(), pane, window);
                    });
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::diff::DiffFileStatus;

    use super::*;

    fn status(file: ReviewFile) -> Option<DiffFileStatus> {
        parse([file]).first().map(DiffFile::status)
    }

    #[test]
    fn a_file_without_hunks_keeps_its_status() {
        assert_eq!(
            status(ReviewFile::new("docs/empty.md", FileStatus::Added, "")),
            Some(DiffFileStatus::Added)
        );
        assert_eq!(
            status(ReviewFile::new("docs/gone.md", FileStatus::Removed, "")),
            Some(DiffFileStatus::Deleted)
        );
        assert_eq!(
            status(ReviewFile::new("docs/new.md", FileStatus::Renamed, "").old_path("docs/old.md")),
            Some(DiffFileStatus::Renamed)
        );
    }

    #[test]
    fn only_hunks_get_the_files_lines_header() {
        let binary = ReviewFile::new(
            "docs/@@.png",
            FileStatus::Modified,
            "Binary files a/docs/@@.png and b/docs/@@.png differ",
        );
        assert!(!binary.git_patch().contains("\n--- "), "{}", binary.git_patch());
        let hunks = ReviewFile::new("lib.rs", FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n");
        assert!(
            hunks
                .git_patch()
                .contains("\n--- a/lib.rs\n+++ b/lib.rs\n@@ -1 +1 @@\n")
        );
        assert_eq!(status(hunks), Some(DiffFileStatus::Modified));
    }

    #[test]
    fn a_file_without_a_patch_says_why_under_its_header() {
        let files = parse([
            ReviewFile::not_shown("assets/logo.png", FileStatus::Added, "Binary file,\n  not shown"),
            ReviewFile::not_shown("Cargo.lock", FileStatus::Modified, "Too large to show"),
            ReviewFile::not_shown("docs/old.svg", FileStatus::Removed, "Binary file, not shown"),
        ]);
        let said: Vec<_> = files
            .iter()
            .map(|file| (file.path().to_string(), file.status(), file.extended_headers().to_vec()))
            .collect();
        assert_eq!(
            said,
            [
                (
                    "assets/logo.png".to_owned(),
                    DiffFileStatus::Added,
                    vec!["Binary file, not shown".into()]
                ),
                (
                    "Cargo.lock".to_owned(),
                    DiffFileStatus::Modified,
                    vec!["Too large to show".into()]
                ),
                (
                    "docs/old.svg".to_owned(),
                    DiffFileStatus::Deleted,
                    vec!["Binary file, not shown".into()]
                ),
            ]
        );
    }

    #[test]
    fn a_reason_is_never_read_as_a_patch() {
        for reason in [
            "@@ -1 +1 @@",
            "--- too large",
            "-- ",
            "+ big",
            "\\ No newline",
            "diff --git a/x b/x",
            "Binary files differ",
            "rename to other.rs",
        ] {
            for status in [FileStatus::Modified, FileStatus::Added] {
                let files = parse([ReviewFile::not_shown("lib.rs", status, reason)]);
                assert_eq!(files.len(), 1, "{reason:?} leaves the file");
                let file = &files[0];
                assert_eq!(file.path().as_ref(), "lib.rs", "{reason:?}");
                assert!(!file.is_binary(), "{reason:?}");
                let said: Vec<_> = file
                    .extended_headers()
                    .iter()
                    .map(|line| line.trim_start_matches('\u{a0}').to_owned())
                    .collect();
                assert_eq!(said, [reason.trim().to_owned()], "{reason:?} is said as is");
            }
        }
        assert!(notice_line(" \n ").is_none(), "a blank reason is no line");
    }

    #[test]
    fn a_files_language_comes_from_its_path_unless_given() {
        let language = |file: ReviewFile| parse([file]).first().map(|file| file.language().to_string());
        assert_eq!(
            language(ReviewFile::new(
                "src/lib.rs",
                FileStatus::Modified,
                "@@ -1 +1 @@\n-a\n+b\n"
            )),
            Some("rust".to_owned())
        );
        assert_eq!(
            language(ReviewFile::new(
                "web/app.ts",
                FileStatus::Modified,
                "@@ -1 +1 @@\n-a\n+b\n"
            )),
            Some("typescript".to_owned())
        );
        assert_eq!(
            language(ReviewFile::new("bin/release", FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n").language("bash")),
            Some("bash".to_owned())
        );
        // Known by name, where gpui-kit's guess misses them.
        for (path, said) in [
            ("Cargo.lock", "toml"),
            ("home/.zshrc", "bash"),
            ("notes.unknown", "text"),
        ] {
            assert_eq!(
                language(ReviewFile::new(path, FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n")),
                Some(said.to_owned()),
                "{path}"
            );
        }
        // Given one, the file keeps it whatever its name says.
        assert_eq!(
            language(ReviewFile::new("Cargo.lock", FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n").language("json")),
            Some("json".to_owned())
        );
    }

    #[test]
    fn an_unknown_language_has_no_grammar_and_draws_plain() {
        assert!(!has_grammar("sh-script"));
        let file = ReviewFile::new("bin/release", FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n").language("sh-script");
        let language = parse([file]).first().map_or_default(|file| file.language());
        assert!(!has_grammar(&language), "{language} is drawn plain");
    }

    #[test]
    fn the_languages_a_review_reads_most_have_a_grammar() {
        // #502: Rust, TypeScript/JavaScript, Go, Python, Java, YAML, JSON, TOML, Markdown, shell.
        let paths = [
            "src/lib.rs",
            "web/app.ts",
            "web/App.tsx",
            "web/index.js",
            "cmd/main.go",
            "tools/run.py",
            "src/Main.java",
            ".github/workflows/ci.yml",
            "package.json",
            "Cargo.toml",
            "README.md",
            "scripts/release.sh",
            // #638: C, C++, HTML, CSS, Make, CMake.
            "src/ring.c",
            "include/ring.h",
            "src/ring.cpp",
            "include/ring.hpp",
            "include/ring.hh",
            "web/index.html",
            "web/site.css",
            "web/site.scss",
            "Makefile",
            "build/flags.mk",
            "CMakeLists.txt",
            "cmake/Ring.cmake",
        ];
        for path in paths {
            let file = ReviewFile::new(path, FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n");
            let language = parse([file]).first().map_or_default(|file| file.language());
            assert!(has_grammar(&language), "{path} ({language}) has no grammar");
        }
    }

    #[test]
    fn a_hunk_miscounted_by_its_header_still_shows() {
        // The header says 1 old and 1 new line; the hunk has 2 of each (#380).
        let file = ReviewFile::new("lib.rs", FileStatus::Modified, "@@ -1 +1 @@\n a\n-b\n+c\n");
        assert_eq!(status(file), Some(DiffFileStatus::Modified));
    }

    /// Assistive technology presses the header's fold with no mouse button and no key.
    #[gpui_kit::test]
    fn a_file_folded_from_its_header_is_no_longer_asked_for(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let file = |path: &'static str| ReviewFile::new(path, FileStatus::Modified, "@@ -1 +1 @@\n-a\n+b\n");
        let (state, cx) =
            cx.add_window_view(|_, cx| Shown(cx.new(|cx| ReviewDiffState::new([file("a.rs"), file("b.rs")], cx))));
        let state = cx.read(|cx| state.read(cx).0.clone());
        let at = ReviewPlace::Line(ReviewLine::new("a.rs", Side::New, 1));
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                assert!(state.scroll_to_thread("thread", &at, window, cx));
            });
        });
        for (folded, asked) in [("b.rs", true), ("a.rs", false)] {
            cx.update(|_, cx| {
                let diff = state.read(cx).diff.clone();
                diff.update(cx, |_, cx| cx.emit(DiffEvent::FileCollapsed(folded.into())));
            });
            assert_eq!(cx.read(|cx| state.read(cx).wanted.is_some()), asked, "{folded} folded");
        }
    }

    /// A window's content that draws nothing of the state it keeps.
    struct Shown(Entity<ReviewDiffState>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
}
