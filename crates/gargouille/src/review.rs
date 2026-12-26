//! A pull or merge request's review, in a tab of its own (round 8, "code review B"), built from
//! the kit's review components: its files at the left (`FileTree`: a list or a tree, with what
//! the user has viewed), its change in one `ReviewDiff` (one column or side by side, as the
//! head's `ViewSwitch` says) with the review threads and the user's drafts under their lines and
//! Viewed in each file's header, the commits it covers picked in the head (`CommitPicker`),
//! "Finish review" opening the review being written (`FinishReview`), and the review's "⋯" menu
//! (`ReviewOptions`). A comment on lines picked in the diff, a reply or an edit is written in a
//! dialog. "Send to agent" picks threads and drafts in a dialog and gives them to the agent of the
//! item's session ([`SendToAgent`], which the shell sends). A link to a file, a commit or a comment
//! on the code opens it there ([`ReviewPage::point_at`]).
//!
//! Everything is read through the bridge's [`ReviewModel`]; every write (a draft, a file viewed,
//! the review, a reply) goes through the engine, and comes back through the bridge.

mod pointed;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Engine, Origin};
use gargouille_model::{
    Action, ChangeCommit, ChangeRange, ChangedFile, ItemKey, NewReviewDraft, ReviewComment, ReviewDraft, ReviewThread,
    Side, Timestamp,
};
use gargouille_ui::tokens::{ActiveDensity as _, ControlSize, Row, Space, Typography, TypographyExt as _, Width};
use gargouille_ui::{
    Alert, AlertVariant, Button, ButtonVariant, Checkbox, Comment, Commit, CommitPicker, CommitPickerLabels,
    CommitSelection, Dialog, Empty, Field, FileTree, FileTreeEvent, FileTreeLabels, FileTreeMode, FileTreeState,
    FinishReview, FinishReviewLabels, Form, IconName, Label, PendingComment, ReviewDiff, ReviewDiffLabels,
    ReviewDiffState, ReviewFile, ReviewLine, ReviewLines, ReviewOptions, ReviewOptionsLabels, ReviewThreadLabels,
    Separator, Textarea, TextareaState, ThreadVisibility, ViewSwitch, close_dialog, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, Role, SharedString,
    Subscription, Task, TestSupportExt as _, WeakEntity, Window, div,
};

use crate::common::words::{full_time, short_time, text};
use crate::state::{Bridge, ChangesRead, ItemModel, ReviewFiles, ReviewModel};

/// What a text written in a dialog is for, once sent.
type Send = Rc<dyn Fn(&mut ReviewPage, String, &mut Context<ReviewPage>)>;

/// Review comments picked to give the agent of the item's session: the shell sends them.
#[derive(Debug, Clone)]
pub struct SendToAgent {
    /// The pull or merge request.
    pub item: ItemKey,
    /// The threads and drafts picked, in the order of the change.
    pub comments: Vec<ReviewComment>,
    /// The files they are on, with their patches.
    pub files: Vec<ChangedFile>,
}

/// A thread or a draft, as picked to send to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Picked {
    /// A thread, by its source's id.
    Thread(String),
    /// A draft, by its id here.
    Draft(i64),
}

/// What "Send to agent" picked.
#[derive(Debug, Default)]
struct Sending {
    /// The comments picked: kept once sent, to send again when sending failed.
    picked: HashSet<Picked>,
    /// It was asked to send nothing: it says to pick a comment.
    nothing: bool,
}

/// A comment that can be sent to the agent: what it is, whether it is resolved (a draft is not),
/// and how the list names it.
struct Pickable {
    picked: Picked,
    resolved: bool,
    label: SharedString,
}

/// A review's tab.
pub struct ReviewPage {
    engine: Arc<Engine>,
    model: Entity<ReviewModel>,
    /// The item: what its source lets the user say of it.
    item: Entity<ItemModel>,
    /// The page's own focus, while the change is not there to take the keys.
    focus: FocusHandle,
    /// The files at the left.
    tree: Entity<FileTreeState>,
    /// The change, once read: every file with a patch.
    changes: Option<Entity<ReviewDiffState>>,
    /// The files read, as the change shows them.
    shown: Option<Arc<ReviewFiles>>,
    /// How the files at the left were shown when the change took their order.
    ordered: Option<FileTreeMode>,
    /// The files folded because they are viewed.
    folded: HashSet<String>,
    /// The old and the new side by side, or one column.
    split: bool,
    /// Which threads are open, as the "⋯" menu says.
    visibility: ThreadVisibility,
    /// Threads (or drafts) folded or opened by hand, by id.
    toggled: HashMap<SharedString, bool>,
    /// What links pointed at in it.
    pointed: pointed::Pointed,
    summary: Entity<TextareaState>,
    verdict: gargouille_ui::Verdict,
    /// Whether "Finish review" is open: closed once the review is sent.
    finishing: bool,
    /// The review was sent: its summary is emptied when next drawn (emptying a text wants
    /// its window).
    sent: bool,
    /// The review on its way to its source, while it is.
    submitting: Option<Task<()>>,
    /// The other writes under way (a draft, a file viewed, a reply), each ending on its own:
    /// one never cancels another's end. By the number each was given.
    writes: HashMap<u64, Task<()>>,
    /// The number the next write gets.
    next_write: u64,
    /// How the last write went, when it failed.
    said: Option<SharedString>,
    /// What "Send to agent" picked.
    sending: Sending,
    _model: Subscription,
    _item: Subscription,
    _tree: Subscription,
    /// Puts the change in the order of the files at the left when they are shown otherwise.
    _tree_mode: Subscription,
    /// Draws the change again when its state changes.
    observing_changes: Option<Subscription>,
}

impl EventEmitter<SendToAgent> for ReviewPage {}

impl std::fmt::Debug for ReviewPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewPage").finish_non_exhaustive()
    }
}

impl ReviewPage {
    /// The review of `key`.
    pub fn new(bridge: &Entity<Bridge>, key: ItemKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let engine = Arc::clone(bridge.read(cx).engine());
        let (model, item) = bridge.update(cx, |bridge, cx| {
            (bridge.open_review(key.clone(), cx), bridge.open(key, cx))
        });
        let observe = cx.observe_in(&model, window, |page, _, window, cx| {
            page.find_pointed(window, cx);
            page.follow(cx);
            // The change is there to take the keys the page kept for it.
            if page.focus.is_focused(window) {
                window.focus(&page.focus_handle(cx), cx);
            }
            cx.notify();
        });
        let observe_item = cx.observe(&item, |_, _, cx| cx.notify());
        let tree = cx.new(|cx| FileTreeState::new([], cx));
        let heard = cx.subscribe_in(&tree, window, |page, _, event: &FileTreeEvent, window, cx| {
            page.heard(event, window, cx);
        });
        let tree_mode = cx.observe(&tree, |page, _, cx| page.follow(cx));
        let summary = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(text("review.summary.placeholder"))
                .rows(3)
        });
        let mut page = Self {
            engine,
            model,
            item,
            focus: cx.focus_handle(),
            tree,
            changes: None,
            shown: None,
            ordered: None,
            folded: HashSet::new(),
            split: true,
            visibility: ThreadVisibility::All,
            toggled: HashMap::new(),
            pointed: pointed::Pointed::default(),
            summary,
            verdict: gargouille_ui::Verdict::Comment,
            finishing: false,
            sent: false,
            submitting: None,
            writes: HashMap::new(),
            next_write: 0,
            said: None,
            sending: Sending::default(),
            _model: observe,
            _item: observe_item,
            _tree: heard,
            _tree_mode: tree_mode,
            observing_changes: None,
        };
        page.follow(cx);
        page
    }

    /// The pull or merge request.
    #[must_use]
    pub fn key(&self, cx: &App) -> ItemKey {
        self.model.read(cx).key().clone()
    }

    /// The verdicts its source offers, as the item's actions say; a comment until they are known.
    fn verdicts(&self, cx: &App) -> Vec<gargouille_ui::Verdict> {
        let mut verdicts: Vec<gargouille_ui::Verdict> = Vec::new();
        for action in self.item.read(cx).view().iter().flat_map(|view| &view.actions) {
            if let Action::Review { verdict, .. } = action {
                let verdict = match verdict {
                    gargouille_model::Verdict::Comment => gargouille_ui::Verdict::Comment,
                    gargouille_model::Verdict::Approve => gargouille_ui::Verdict::Approve,
                    gargouille_model::Verdict::RequestChanges => gargouille_ui::Verdict::RequestChanges,
                };
                if !verdicts.contains(&verdict) {
                    verdicts.push(verdict);
                }
            }
        }
        if verdicts.is_empty() {
            verdicts.push(gargouille_ui::Verdict::Comment);
        }
        verdicts
    }

    /// The state of the files at the left: their order, the one selected.
    #[must_use]
    pub fn tree_state(&self) -> &Entity<FileTreeState> {
        &self.tree
    }

    /// The state of the change shown, once read: what is folded, the lines selected.
    #[must_use]
    pub fn changes_state(&self) -> Option<&Entity<ReviewDiffState>> {
        self.changes.as_ref()
    }

    /// Follows the model: the change shown (made once, its files replaced when read again), the
    /// files at the left with what is viewed and commented, the viewed ones folded.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let ChangesRead::Read(files) = self.model.read(cx).changes().clone() else {
            return;
        };
        let mode = self.tree.read(cx).mode();
        if self.shown.as_ref().is_none_or(|shown| !Arc::ptr_eq(shown, &files)) || self.ordered != Some(mode) {
            let diffed = review_files(&files, mode);
            if let Some(changes) = &self.changes {
                changes.update(cx, |changes, cx| changes.set_files(diffed, cx));
            } else {
                let changes = cx.new(|cx| ReviewDiffState::new(diffed, cx));
                self.observing_changes = Some(cx.observe(&changes, |_, _, cx| cx.notify()));
                self.changes = Some(changes);
            }
            self.shown = Some(Arc::clone(&files));
            self.ordered = Some(mode);
        }
        let model = self.model.read(cx);
        let mut listed = Vec::with_capacity(files.changes.files.len());
        let mut viewed = HashSet::new();
        for (index, file) in files.changes.files.iter().enumerate() {
            let version = files.versions.get(index).map_or("", String::as_str);
            let seen = model.is_viewed(&file.path, version);
            let comments = files
                .changes
                .threads
                .iter()
                .filter(|thread| thread.path == file.path)
                .count()
                + model.drafts().iter().filter(|draft| draft.path == file.path).count();
            listed.push(
                gargouille_ui::ChangedFile::new(
                    file.path.clone(),
                    usize::try_from(file.added).unwrap_or(usize::MAX),
                    usize::try_from(file.removed).unwrap_or(usize::MAX),
                )
                .comments(comments)
                .viewed(seen),
            );
            if seen {
                viewed.insert(file.path.clone());
            }
        }
        if self.tree.read(cx).files() != listed.as_slice() {
            self.tree.update(cx, |tree, cx| tree.set_files(listed, cx));
        }
        if viewed != self.folded
            && let Some(changes) = &self.changes
        {
            let (folded, unfolded) = (&self.folded, self.pointed.unfolded.as_ref());
            changes.update(cx, |changes, cx| {
                for path in viewed.symmetric_difference(folded) {
                    let fold = viewed.contains(path);
                    // Known to be viewed only after it was opened: it stays open.
                    if !(fold && unfolded == Some(path)) {
                        changes.set_folded(path, fold, cx);
                    }
                }
            });
            self.folded = viewed;
        }
    }

    /// What the files at the left ask: open a file (unfolded if viewed, still marked so, its
    /// header brought into view, the change given the focus), or mark it viewed or not.
    fn heard(&mut self, event: &FileTreeEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            FileTreeEvent::Open(path) => {
                self.open_file(path, window, cx);
            }
            FileTreeEvent::Viewed { path, viewed } => self.set_viewed(path, *viewed, cx),
        }
    }

    /// Opens the file at `path` in the change: unfolded if viewed, still marked so, its header
    /// brought to the top, the change given the focus. Whether the change has it.
    fn open_file(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(changes) = &self.changes else { return false };
        let opened = changes.update(cx, |changes, cx| {
            changes.set_folded(path, false, cx);
            changes.scroll_to_file(path, window, cx)
        });
        if opened {
            self.pointed.unfolded = Some(path.to_owned());
        }
        opened
    }

    /// Runs `write` (an engine call) as the page's one write; a failure is said.
    fn write<T: 'static>(
        &mut self,
        write: impl Future<Output = gargouille_engine::Result<T>> + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.said = None;
        let number = self.next_write;
        self.next_write += 1;
        let task = cx.spawn(async move |page, cx| {
            let outcome = write.await;
            let _ = page.update(cx, |page, cx| {
                page.writes.remove(&number);
                match outcome {
                    Ok(value) => then(page, value, cx),
                    Err(error) => page.said = Some(error.to_string().into()),
                }
                cx.notify();
            });
        });
        self.writes.insert(number, task);
        cx.notify();
    }

    /// Opens a dialog to write a text (`title`, its field `label`, starting with `initial`);
    /// `verb` sends it to `send`.
    #[allow(clippy::too_many_arguments, reason = "a dialog's parts")]
    fn write_in_dialog(
        title: SharedString,
        label: SharedString,
        verb: SharedString,
        initial: Option<String>,
        send: Send,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| {
            let state = TextareaState::new(window, cx)
                .placeholder(text("review.write.placeholder"))
                .rows(4);
            match initial {
                Some(initial) => state.default_value(initial),
                None => state,
            }
        });
        let page = cx.entity().downgrade();
        open_dialog(window, cx, move |_, _| {
            let (field, written, page) = (state.clone(), state.clone(), page.clone());
            let (label, send) = (label.clone(), Rc::clone(&send));
            Dialog::new(title.clone())
                .body(move |_, _| Textarea::new("review-write", &field, label.clone()).into_any_element())
                .action(text("review.cancel"), false, |_, _, _| {})
                .checked_action(verb.clone(), true, move |_, _, cx| {
                    let body = written.read(cx).value().trim().to_owned();
                    if body.is_empty() {
                        return false;
                    }
                    let send = Rc::clone(&send);
                    let _ = page.update(cx, |page, cx| send(page, body, cx));
                    true
                })
        });
    }

    /// Writes a comment on `lines`, kept as a draft.
    fn comment(lines: &ReviewLines, window: &mut Window, cx: &mut Context<Self>) {
        let (start, line) = (lines.start.min(lines.end), lines.end.max(lines.start));
        // A selection across both sides (one column): the comment goes on its last line.
        let start_line = (lines.side == lines.end_side && start < line).then_some(start);
        let (path, side) = (lines.path.to_string(), lines.end_side);
        let title = rust_i18n::t!(
            "review.comment.title",
            at = lines_said(side, start_line, Some(line)),
            file = file_name(&path)
        )
        .into_owned();
        let send: Send = Rc::new(move |page, body, cx| {
            let draft = NewReviewDraft {
                item: page.key(cx),
                path: path.clone(),
                side,
                start_line,
                line,
                body,
            };
            let add = page.engine.add_review_draft(draft);
            page.write(add, |_, _, _| {}, cx);
        });
        Self::write_in_dialog(
            title.into(),
            text("review.draft"),
            text("review.draft.save"),
            None,
            send,
            window,
            cx,
        );
    }

    /// Edits draft `draft`.
    fn edit(draft: &ReviewDraft, window: &mut Window, cx: &mut Context<Self>) {
        let id = draft.id;
        let send: Send = Rc::new(move |page, body, cx| {
            let edit = page.engine.edit_review_draft(id, body);
            page.write(edit, |_, _, _| {}, cx);
        });
        Self::write_in_dialog(
            text("review.edit.title"),
            text("review.draft"),
            text("review.draft.save"),
            Some(draft.body.clone()),
            send,
            window,
            cx,
        );
    }

    /// Writes a reply in thread `thread`.
    fn reply(thread: String, window: &mut Window, cx: &mut Context<Self>) {
        let send: Send = Rc::new(move |page, body, cx| {
            let action = Action::Reply {
                thread: thread.clone(),
                body,
            };
            let send = page.engine.perform(page.key(cx), action, Origin::Click);
            let model = page.model.clone();
            page.write(
                send,
                // The thread as the source has it now.
                move |_, _, cx| model.update(cx, ReviewModel::read_changes),
                cx,
            );
        });
        Self::write_in_dialog(
            text("review.reply.title"),
            text("review.reply"),
            text("review.reply.send"),
            None,
            send,
            window,
            cx,
        );
    }

    /// Submits the review: `verdict`, the summary, the drafts, on the head read.
    fn submit(&mut self, verdict: gargouille_ui::Verdict, cx: &mut Context<Self>) {
        let ChangesRead::Read(files) = self.model.read(cx).changes() else {
            return;
        };
        if self.submitting.is_some() {
            return;
        }
        let head = Some(files.changes.head.clone()).filter(|head| !head.is_empty());
        let verdict = match verdict {
            gargouille_ui::Verdict::Comment => gargouille_model::Verdict::Comment,
            gargouille_ui::Verdict::Approve => gargouille_model::Verdict::Approve,
            gargouille_ui::Verdict::RequestChanges => gargouille_model::Verdict::RequestChanges,
        };
        let body = self.summary.read(cx).value().trim().to_owned();
        let submit = self.engine.submit_review(self.key(cx), verdict, body, head);
        let model = self.model.clone();
        self.said = None;
        self.submitting = Some(cx.spawn(async move |page, cx| {
            let sent = submit.await;
            let _ = page.update(cx, |page, cx| {
                // Sent or refused: its form may be used again.
                page.submitting = None;
                match sent {
                    Ok(_) => {
                        page.finishing = false;
                        page.verdict = gargouille_ui::Verdict::Comment;
                        page.sent = true;
                        model.update(cx, ReviewModel::read_changes);
                    }
                    Err(error) => page.said = Some(error.to_string().into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Forgets the review being written: its drafts and its summary.
    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let discarding = self.engine.discard_review_drafts(self.key(cx));
        self.summary.update(cx, |summary, cx| summary.set_value("", window, cx));
        self.write(discarding, |_, _, _| {}, cx);
    }

    /// Marks file `path` viewed in the version read, or not.
    fn set_viewed(&mut self, path: &str, viewed: bool, cx: &mut Context<Self>) {
        let Some(files) = &self.shown else { return };
        let Some(index) = files.changes.files.iter().position(|file| file.path == path) else {
            return;
        };
        // The user's choice: it is no longer held open.
        self.pointed.unfolded.take_if(|unfolded| unfolded == path);
        let version = viewed.then(|| files.versions.get(index).cloned().unwrap_or_default());
        let set = self.engine.set_file_viewed(self.key(cx), path.to_owned(), version);
        self.write(set, |_, (), _| {}, cx);
    }

    /// The threads and drafts that can be sent to the agent, in the order of the change: the
    /// threads, then the drafts.
    fn pickable(&self, cx: &App) -> Vec<Pickable> {
        let threads = self.shown.iter().flat_map(|files| files.changes.threads.iter());
        let mut pickable: Vec<Pickable> = threads
            .map(|thread| {
                let (author, text) = thread
                    .comments
                    .first()
                    .map_or_else(Default::default, |first| (first.author.as_str(), first.body.as_str()));
                let label = pickable_label(&thread.path, thread.side, thread.start_line, thread.line, author, text);
                let label = if thread.resolved {
                    rust_i18n::t!("review.send.resolved", comment = label).into_owned()
                } else {
                    label
                };
                Pickable {
                    picked: Picked::Thread(thread.id.clone()),
                    resolved: thread.resolved,
                    label: label.into(),
                }
            })
            .collect();
        pickable.extend(self.model.read(cx).drafts().iter().map(|draft| {
            let you = text("review.you");
            Pickable {
                picked: Picked::Draft(draft.id),
                resolved: false,
                label: pickable_label(
                    &draft.path,
                    draft.side,
                    draft.start_line,
                    Some(draft.line),
                    &you,
                    &draft.body,
                )
                .into(),
            }
        }));
        pickable
    }

    /// Opens "Send to agent": the threads and drafts to pick, those picked last time still picked
    /// (sending failed, or more to send), else every unresolved one; sending closes it and gives
    /// the shell those picked.
    fn open_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pickable = self.pickable(cx);
        self.sending
            .picked
            .retain(|picked| pickable.iter().any(|pickable| &pickable.picked == picked));
        if self.sending.picked.is_empty() {
            self.sending.picked = pickable
                .into_iter()
                .filter(|pickable| !pickable.resolved)
                .map(|pickable| pickable.picked)
                .collect();
        }
        self.sending.nothing = false;
        let page = cx.entity().downgrade();
        open_dialog(window, cx, move |_, _| {
            let (body, send) = (page.clone(), page.clone());
            Dialog::new(text("review.send.title"))
                .description(text("review.send.description"))
                .body(move |_, cx| send_form(&body, cx))
                .action(text("review.cancel"), false, |_, _, _| {})
                .checked_action(text("review.send.send"), true, move |_, window, cx| {
                    let picked = send
                        .upgrade()
                        .is_some_and(|page| !page.read(cx).sending.picked.is_empty());
                    if picked {
                        // The dialog closes before the shell opens what it opens (a session's form).
                        close_dialog(window, cx);
                        let _ = send.update(cx, |page, cx| page.send(cx));
                    } else {
                        let _ = send.update(cx, |page, cx| {
                            page.sending.nothing = true;
                            cx.notify();
                        });
                    }
                    false
                })
        });
    }

    /// Picks comment `picked`, or leaves it out.
    fn pick(&mut self, picked: Picked, on: bool, cx: &mut Context<Self>) {
        self.sending.nothing = false;
        if on {
            self.sending.picked.insert(picked);
        } else {
            self.sending.picked.remove(&picked);
        }
        cx.notify();
    }

    /// Picks every unresolved comment, or none.
    fn pick_unresolved(&mut self, on: bool, cx: &mut Context<Self>) {
        self.sending.nothing = false;
        self.sending.picked = if on {
            self.pickable(cx)
                .into_iter()
                .filter(|pickable| !pickable.resolved)
                .map(|pickable| pickable.picked)
                .collect()
        } else {
            HashSet::new()
        };
        cx.notify();
    }

    /// Gives the shell the comments picked, with the files they are on.
    fn send(&mut self, cx: &mut Context<Self>) {
        let picked = &self.sending.picked;
        let Some(files) = &self.shown else { return };
        let threads = files
            .changes
            .threads
            .iter()
            .filter(|thread| picked.contains(&Picked::Thread(thread.id.clone())));
        let mut comments: Vec<ReviewComment> = threads.cloned().map(ReviewComment::Thread).collect();
        let drafts = self.model.read(cx).drafts().iter();
        comments.extend(
            drafts
                .filter(|draft| picked.contains(&Picked::Draft(draft.id)))
                .cloned()
                .map(ReviewComment::Draft),
        );
        if comments.is_empty() {
            return;
        }
        let on = |file: &ChangedFile| {
            comments.iter().any(|comment| match comment {
                ReviewComment::Thread(thread) => thread.path == file.path,
                ReviewComment::Draft(draft) => draft.path == file.path,
            })
        };
        let files = files.changes.files.iter().filter(|file| on(file)).cloned().collect();
        let item = self.key(cx);
        cx.emit(SendToAgent { item, comments, files });
    }

    /// Whether the thread `id` (resolved or not) is folded: open when a link opened it, else as
    /// folded by hand, else as the "⋯" menu says.
    fn folds(&self, id: &SharedString, resolved: bool) -> bool {
        !self.pointed.opened.contains(id)
            && self
                .toggled
                .get(id)
                .copied()
                .unwrap_or_else(|| self.visibility.folds(resolved))
    }

    /// The user folded the thread `id` by hand, or opened it: a link no longer holds it open.
    fn toggle(&mut self, id: SharedString, folded: bool, cx: &mut Context<Self>) {
        self.pointed.opened.remove(&id);
        self.toggled.insert(id, folded);
        cx.notify();
    }

    /// What the head shows at its end: the commits covered, one column or side by side, Finish
    /// review, the review's "⋯" menu.
    pub fn head_trailing(page: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let this = page.read(cx);
        let model = this.model.read(cx);
        let mut trailing = Vec::new();
        // The commits last read: still offered when a read fails, to pick others.
        if !model.commits().is_empty() {
            trailing.push(commit_picker(page, model.commits(), model.range()).into_any_element());
        }
        let mode = page.downgrade();
        trailing.push(
            ViewSwitch::new("review-mode", text("review.mode"))
                .view(text("review.mode.unified"))
                .view(text("review.mode.split"))
                .selected(usize::from(this.split))
                .size(ControlSize::Sm)
                .on_select(move |index, _, cx| {
                    let _ = mode.update(cx, |page, cx| {
                        page.split = *index == 1;
                        cx.notify();
                    });
                })
                .into_any_element(),
        );
        let pending: Vec<PendingComment> = model
            .drafts()
            .iter()
            .map(|draft| PendingComment::new(format!("{}:{}", file_name(&draft.path), draft.line), draft.body.clone()))
            .collect();
        let (open, verdict, submit, discard, threads, send) = (
            page.downgrade(),
            page.downgrade(),
            page.downgrade(),
            page.downgrade(),
            page.downgrade(),
            page.downgrade(),
        );
        let commented = !model.drafts().is_empty()
            || this
                .shown
                .as_ref()
                .is_some_and(|files| !files.changes.threads.is_empty());
        trailing.push(
            Button::new("review-send", text("review.send.button"))
                .leading_icon(IconName::Bot)
                .variant(ButtonVariant::Outline)
                .size(ControlSize::Sm)
                .disabled(!commented)
                .on_click(move |_, window, cx| {
                    let _ = send.update(cx, |page, cx| page.open_send(window, cx));
                })
                .into_any_element(),
        );
        trailing.push(
            FinishReview::new("review-finish", &this.summary, finish_labels())
                .verdicts(this.verdicts(cx))
                .pending(pending)
                .verdict(this.verdict)
                .submitting(this.submitting.is_some())
                .open(this.finishing)
                .on_open_change(move |shown, _, cx| {
                    let _ = open.update(cx, |page, cx| {
                        page.finishing = *shown;
                        cx.notify();
                    });
                })
                .on_verdict(move |chosen, _, cx| {
                    let _ = verdict.update(cx, |page, cx| {
                        page.verdict = *chosen;
                        cx.notify();
                    });
                })
                .on_submit(move |chosen, _, cx| {
                    let _ = submit.update(cx, |page, cx| page.submit(*chosen, cx));
                })
                .on_discard(move |window, cx| {
                    let _ = discard.update(cx, |page, cx| page.discard(window, cx));
                })
                .into_any_element(),
        );
        trailing.push(
            ReviewOptions::new("review-options", review_options_labels())
                .threads(this.visibility)
                .on_threads(move |visibility, _, cx| {
                    let _ = threads.update(cx, |page, cx| {
                        page.visibility = *visibility;
                        // The menu's choice wins over what was folded by hand, or opened by a link.
                        page.toggled.clear();
                        page.pointed.opened.clear();
                        cx.notify();
                    });
                })
                .into_any_element(),
        );
        trailing
    }

    /// The change: one diff for every file, threads and drafts under their lines.
    fn changes(&self, changes: &Entity<ReviewDiffState>, files: &ReviewFiles, cx: &mut Context<Self>) -> ReviewDiff {
        let (viewed, comment) = (cx.entity().downgrade(), cx.entity().downgrade());
        let mut diff = ReviewDiff::new("review-changes", changes, review_diff_labels())
            .split(self.split)
            .viewed(self.folded.iter().map(|path| SharedString::from(path.clone())))
            .on_viewed(move |path, seen, _, cx| {
                let _ = viewed.update(cx, |page, cx| page.set_viewed(path, seen, cx));
            })
            .on_comment(move |lines, window, cx| {
                let _ = comment.update(cx, |_, cx| Self::comment(lines, window, cx));
            });
        let now = Timestamp::now();
        // Once for every thread: each builder clones it.
        let labels = review_thread_labels();
        for (thread, line) in files.changes.threads.iter().zip(&files.thread_lines) {
            let built = self.thread(thread, now, &labels, cx);
            diff = match *line {
                Some(line) => diff.thread(ReviewLine::new(thread.path.clone(), thread.side, line), built),
                // Its line is gone, or not shown: on the whole file.
                None => diff.file_thread(thread.path.clone(), built),
            };
        }
        let drafts = self.model.read(cx).drafts().to_vec();
        for draft in &drafts {
            let at = ReviewLine::new(draft.path.clone(), draft.side, draft.line);
            diff = diff.thread(at, self.draft(draft, &labels, cx));
        }
        diff
    }

    /// A review thread under its line: its comments, Reply; folded as asked.
    fn thread(
        &self,
        thread: &ReviewThread,
        now: Timestamp,
        labels: &ReviewThreadLabels,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> gargouille_ui::ReviewThread + 'static {
        let id = thread_element(&thread.id);
        let labels = labels.clone();
        let collapsed = self.folds(&id, thread.resolved);
        let thread = thread.clone();
        let model = self.model.read(cx);
        let avatars: Vec<_> = thread
            .comments
            .iter()
            .map(|comment| model.avatar(comment.avatar.as_deref()))
            .collect();
        let pointed = self.comment_pointed_at();
        let page = cx.entity().downgrade();
        move |_, _| {
            let at = lines_said(thread.side, thread.start_line, thread.line);
            let label = rust_i18n::t!("review.thread.label", at = at, file = file_name(&thread.path)).into_owned();
            let mut view = gargouille_ui::ReviewThread::new(ElementId::Name(id.clone()), label, labels.clone())
                .resolved(thread.resolved)
                .collapsed(collapsed);
            for (index, comment) in thread.comments.iter().enumerate() {
                let part = |part: &str| ElementId::Name(format!("{id}-{index}-{part}").into());
                let shown = Comment::new(part("comment"), comment.author.clone())
                    .size(ControlSize::Sm)
                    .time(gargouille_ui::RelativeTime::new(
                        part("time"),
                        short_time(comment.at, now),
                        full_time(comment.at),
                    ))
                    .body(
                        Label::new(comment.body.clone())
                            .id(part("body"))
                            .typography(Typography::Sm),
                    );
                let shown = match avatars.get(index).cloned().flatten() {
                    Some(avatar) => shown.avatar(avatar),
                    None => shown,
                };
                let shown = match &pointed {
                    Some((id, highlight, said)) if *id == comment.id => shown.highlighted(highlight, said.clone()),
                    _ => shown,
                };
                view = view.comment(if comment.author_is_bot {
                    shown.role(text("comment.bot"))
                } else {
                    shown
                });
            }
            if let Some(first) = thread.comments.first() {
                view = view.excerpt(first.body.clone());
            }
            let (toggle, reply, thread_id, toggled) = (page.clone(), page.clone(), thread.id.clone(), id.clone());
            view.on_toggle(move |folded, _, cx| {
                let _ = toggle.update(cx, |page, cx| page.toggle(toggled.clone(), *folded, cx));
            })
            .on_reply(move |window, cx| {
                let _ = reply.update(cx, |_, cx| Self::reply(thread_id.clone(), window, cx));
            })
        }
    }

    /// A draft under its line: the user's comment, not sent yet; Edit, Delete.
    fn draft(
        &self,
        draft: &ReviewDraft,
        labels: &ReviewThreadLabels,
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App) -> gargouille_ui::ReviewThread + 'static {
        let id: SharedString = format!("review-draft-{}", draft.id).into();
        let labels = labels.clone();
        let collapsed = self.folds(&id, false);
        let draft = draft.clone();
        let page = cx.entity().downgrade();
        let engine = Arc::clone(&self.engine);
        move |_, _| {
            let at = lines_said(draft.side, draft.start_line, Some(draft.line));
            let label = rust_i18n::t!("review.draft.label", at = at, file = file_name(&draft.path)).into_owned();
            let comment = Comment::new(ElementId::Name(format!("{id}-comment").into()), text("review.you")).body(
                Label::new(draft.body.clone())
                    .id(ElementId::Name(format!("{id}-body").into()))
                    .typography(Typography::Sm),
            );
            let (toggle, edit, delete, toggled) = (page.clone(), page.clone(), page.clone(), id.clone());
            let (shown, engine, draft_id) = (draft.clone(), Arc::clone(&engine), draft.id);
            gargouille_ui::ReviewThread::pending(ElementId::Name(id.clone()), label, comment, labels.clone())
                .excerpt(draft.body.clone())
                .collapsed(collapsed)
                .on_toggle(move |folded, _, cx| {
                    let _ = toggle.update(cx, |page, cx| page.toggle(toggled.clone(), *folded, cx));
                })
                .on_edit(move |window, cx| {
                    let _ = edit.update(cx, |_, cx| Self::edit(&shown, window, cx));
                })
                .on_delete(move |_, cx| {
                    let deleting = engine.delete_review_draft(draft_id);
                    let _ = delete.update(cx, |page, cx| page.write(deleting, |_, _, _| {}, cx));
                })
        }
    }
}

/// The id of the element drawing the thread `id`, its source's.
fn thread_element(id: &str) -> SharedString {
    format!("review-thread-{id}").into()
}

/// How "Send to agent" names a comment: where it is (its path: two files may share a name), who
/// started it, how it starts.
fn pickable_label(path: &str, side: Side, start: Option<u32>, line: Option<u32>, author: &str, body: &str) -> String {
    let text = body.lines().next().unwrap_or_default();
    rust_i18n::t!(
        "review.send.thread",
        path = path,
        at = lines_said(side, start, line),
        author = author,
        text = text
    )
    .into_owned()
}

/// "Send to agent"'s form: All unresolved, then each thread and draft, a checkbox each.
fn send_form(page: &WeakEntity<ReviewPage>, cx: &mut App) -> AnyElement {
    let Some(entity) = page.upgrade() else {
        return div().into_any_element();
    };
    let state = entity.read(cx);
    let pickable = state.pickable(cx);
    let unresolved: Vec<&Picked> = pickable
        .iter()
        .filter(|pickable| !pickable.resolved)
        .map(|pickable| &pickable.picked)
        .collect();
    let picked = unresolved
        .iter()
        .filter(|picked| state.sending.picked.contains(**picked))
        .count();
    let toggle_all = page.clone();
    let all = Checkbox::new("review-send-all", text("review.send.all"));
    // All of them, none, or some.
    let all = match picked {
        0 => all.checked(false),
        some if some == unresolved.len() => all.checked(true),
        _ => all.indeterminate(),
    }
    .disabled(unresolved.is_empty())
    .on_change(move |on, _, cx| {
        let _ = toggle_all.update(cx, |page, cx| page.pick_unresolved(*on, cx));
    });
    let rows = pickable.into_iter().map(|pickable| {
        let id = match &pickable.picked {
            Picked::Thread(id) => format!("review-send-thread-{id}"),
            Picked::Draft(id) => format!("review-send-draft-{id}"),
        };
        let (page, choice) = (page.clone(), pickable.picked.clone());
        Checkbox::new(ElementId::Name(id.into()), pickable.label)
            .checked(state.sending.picked.contains(&pickable.picked))
            .on_change(move |on, _, cx| {
                let _ = page.update(cx, |page, cx| page.pick(choice.clone(), *on, cx));
            })
    });
    let list = div()
        .id("review-send-list")
        .flex()
        .flex_col()
        .gap(Space::Xs)
        .max_h(cx.density().rows_height(Row::OneLine, 8))
        .overflow_y_scroll()
        .child(all)
        .child(Separator::horizontal())
        .children(rows);
    let none = state.sending.picked.is_empty() && state.sending.nothing;
    Form::new("review-send-form", text("review.send.title"))
        .field(
            Field::new("review-send-comments", text("review.send.comments"))
                .error(none.then(|| text("review.send.none")))
                .control(list),
        )
        .into_any_element()
}

/// The files of `files` as the diff shows them, in the order of the files at the left in
/// `mode`: a file without a patch (binary, too large) keeps its header and says why.
fn review_files(files: &ReviewFiles, mode: FileTreeMode) -> Vec<ReviewFile> {
    let mut listed: Vec<&gargouille_model::ChangedFile> = files.changes.files.iter().collect();
    listed.sort_by(|a, b| tree_order(&a.path, &b.path, mode));
    listed
        .into_iter()
        .map(|file| {
            let shown = match &file.patch {
                Some(patch) => ReviewFile::new(file.path.clone(), file.status, patch.clone()),
                None => ReviewFile::not_shown(file.path.clone(), file.status, text("review.file_not_shown")),
            };
            match &file.old_path {
                Some(old) => shown.old_path(old.clone()),
                None => shown,
            }
        })
        .collect()
}

/// The order of the files at the left (`FileTree`) in `mode`, for the change to read the same:
/// by path in a list; in a tree, folders before files at each level, each by name.
fn tree_order(a: &str, b: &str, mode: FileTreeMode) -> std::cmp::Ordering {
    if mode == FileTreeMode::List {
        return a.cmp(b);
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split('/').collect(), b.split('/').collect());
    for (index, (x, y)) in a.iter().zip(&b).enumerate() {
        let (x_file, y_file) = (index + 1 == a.len(), index + 1 == b.len());
        if x_file != y_file {
            // The folder first.
            return x_file.cmp(&y_file);
        }
        match x.cmp(y) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
}

/// The commits the review covers, picked under its button: all of them, or a run of them (the
/// source reads a range: from the first picked to the last).
fn commit_picker(page: &Entity<ReviewPage>, commits: &[ChangeCommit], range: &ChangeRange) -> CommitPicker {
    let now = Timestamp::now();
    let index = |sha: &str| commits.iter().position(|commit| commit.sha == sha);
    let selection = match range {
        ChangeRange::All => CommitSelection::All,
        ChangeRange::Commits { first, last } => match (index(first), index(last)) {
            (Some(first), Some(last)) if first <= last => CommitSelection::Range { first, last },
            _ => CommitSelection::All,
        },
    };
    let shas: Vec<String> = commits.iter().map(|commit| commit.sha.clone()).collect();
    let page = page.downgrade();
    CommitPicker::new(
        "review-commits",
        commits
            .iter()
            .map(|commit| {
                Commit::new(
                    commit.short_sha().to_owned(),
                    commit.title.clone(),
                    commit.at.map_or_else(SharedString::default, |at| short_time(at, now)),
                )
            })
            .collect::<Vec<_>>(),
        commit_labels(),
    )
    .selection(selection)
    .size(ControlSize::Sm)
    .on_change(move |selection, _, cx| {
        let range = range_of(selection, &shas);
        let _ = page.update(cx, |page, cx| page.choose_range(range, cx));
    })
}

/// The files' words, in the user's language.
fn file_tree_labels() -> FileTreeLabels {
    FileTreeLabels {
        title: text("review.files"),
        show_as: text("review.files.show_as"),
        list: text("review.files.list"),
        tree: text("review.files.tree"),
        collapse_all: text("review.files.collapse_all"),
        expand_all: text("review.files.expand_all"),
        progress: text("review.files.progress"),
        empty: text("review.files.empty"),
        empty_description: text("review.files.empty_description"),
        file_viewed: text("review.files.file_viewed"),
        viewed: Rc::new(|viewed, count| {
            rust_i18n::t!("review.files.viewed", viewed = viewed, count = count)
                .into_owned()
                .into()
        }),
        comments: Rc::new(|count| match count {
            1 => text("review.files.one_comment"),
            count => rust_i18n::t!("review.files.comments", count = count)
                .into_owned()
                .into(),
        }),
        mark_viewed: Rc::new(|path| {
            rust_i18n::t!("review.files.mark_viewed", path = path)
                .into_owned()
                .into()
        }),
    }
}

/// The review menu's words, in the user's language.
fn review_options_labels() -> ReviewOptionsLabels {
    ReviewOptionsLabels {
        button: text("review.options"),
        threads: text("review.options.threads"),
        show_all: text("review.options.show_all"),
        hide_all: text("review.options.hide_all"),
        hide_resolved: text("review.options.hide_resolved"),
    }
}

/// A review thread's words, in the user's language.
fn review_thread_labels() -> ReviewThreadLabels {
    ReviewThreadLabels {
        pending: text("review.thread.pending"),
        resolved: text("review.thread.resolved"),
        reply: text("review.reply"),
        resolve: text("review.thread.resolve"),
        unresolve: text("review.thread.unresolve"),
        edit: text("review.thread.edit"),
        delete: text("review.thread.delete"),
        comments: Rc::new(|count| match count {
            1 => text("review.thread.one_comment"),
            count => rust_i18n::t!("review.thread.comments", count = count)
                .into_owned()
                .into(),
        }),
        replies: Rc::new(replies_said),
        more_replies: Rc::new(|count| match count {
            1 => text("review.thread.one_more_reply"),
            count => rust_i18n::t!("review.thread.more_replies", count = count)
                .into_owned()
                .into(),
        }),
        folded: Rc::new(|label, replies| {
            rust_i18n::t!("review.thread.folded", label = label, replies = replies_said(replies))
                .into_owned()
                .into()
        }),
    }
}

/// "1 reply", "4 replies".
fn replies_said(count: usize) -> SharedString {
    match count {
        1 => text("review.thread.one_reply"),
        count => rust_i18n::t!("review.thread.replies", count = count)
            .into_owned()
            .into(),
    }
}

/// The change's words, in the user's language.
fn review_diff_labels() -> ReviewDiffLabels {
    ReviewDiffLabels {
        changes: text("review.changes"),
        viewed: text("review.diff.viewed"),
        viewed_file: Rc::new(|path| {
            rust_i18n::t!("review.files.mark_viewed", path = path)
                .into_owned()
                .into()
        }),
        comment_file: Rc::new(|path| {
            rust_i18n::t!("review.diff.comment_file", path = path)
                .into_owned()
                .into()
        }),
        comment_file_tooltip: text("review.diff.comment_file.tooltip"),
    }
}

/// The commit picker's words, in the user's language.
fn commit_labels() -> CommitPickerLabels {
    CommitPickerLabels {
        all: text("review.commits.all"),
        since_last_review: text("review.commits.since_last_review"),
        choose: text("review.commits.choose"),
        new: text("review.commits.new"),
        menu: text("review.commits.menu"),
        commits: Rc::new(|count| match count {
            1 => text("review.commits.one_count"),
            count => rust_i18n::t!("review.commits.count", count = count).into_owned().into(),
        }),
        some: Rc::new(|some, count| {
            rust_i18n::t!("review.commits.some", some = some, count = count)
                .into_owned()
                .into()
        }),
        one: Rc::new(|sha| rust_i18n::t!("review.commits.one", sha = sha).into_owned().into()),
    }
}

/// Finish review's words, in the user's language.
fn finish_labels() -> FinishReviewLabels {
    FinishReviewLabels {
        button: text("review.finish.button"),
        title: text("review.finish.title"),
        pending: Rc::new(|count| {
            rust_i18n::t!("review.finish.pending", count = count)
                .into_owned()
                .into()
        }),
        pending_list: text("review.finish.pending_list"),
        summary: text("review.finish.summary"),
        verdict: text("review.finish.verdict"),
        comment: text("review.finish.comment"),
        approve: text("review.finish.approve"),
        request_changes: text("review.finish.request_changes"),
        submit: text("review.finish.submit"),
        discard: text("review.finish.discard"),
        own_change: text("review.finish.own_change"),
    }
}

/// The range a selection of the commits `shas` reads: all of them, or from the first picked to
/// the last.
fn range_of(selection: &CommitSelection, shas: &[String]) -> ChangeRange {
    let picked = selection.commits(shas.len(), None);
    match (picked.start, picked.end.checked_sub(1)) {
        (first, Some(last)) if first <= last && picked.len() < shas.len() => ChangeRange::Commits {
            first: shas[first].clone(),
            last: shas[last].clone(),
        },
        _ => ChangeRange::All,
    }
}

/// Where comments are: "line 12", "lines 4–6", before the change "(before)".
fn lines_said(side: Side, start: Option<u32>, line: Option<u32>) -> String {
    let at = match (start, line) {
        (_, None) => text("review.line.gone").to_string(),
        (Some(start), Some(line)) if start < line => {
            rust_i18n::t!("review.lines", start = start, end = line).into_owned()
        }
        (_, Some(line)) => rust_i18n::t!("review.line", line = line).into_owned(),
    };
    match side {
        Side::New => at,
        Side::Old => rust_i18n::t!("review.before", at = at).into_owned(),
    }
}

/// The name of `path`'s file.
fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

impl Render for ReviewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.sent) {
            self.summary.update(cx, |summary, cx| summary.set_value("", window, cx));
        }
        let changes = self.model.read(cx).changes().clone();
        let body = match (changes, self.changes.clone()) {
            (ChangesRead::Failed { why, .. }, _) => {
                let model = self.model.clone();
                div()
                    .p(Space::Md)
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(Space::Sm)
                    .child(
                        div()
                            .id("review-failed")
                            .test_support()
                            .role(Role::Alert)
                            .aria_label(why.clone())
                            .w_full()
                            .child(Alert::new("review-failed-alert", AlertVariant::Destructive, why)),
                    )
                    .child(
                        Button::new("review-retry", text("review.retry"))
                            .size(ControlSize::Sm)
                            .on_click(move |_, _, cx| model.update(cx, ReviewModel::read_changes)),
                    )
                    .into_any_element()
            }
            (ChangesRead::Read(files), _) if files.changes.files.is_empty() => div()
                .size_full()
                .flex()
                .flex_col()
                .children(self.render_missing(cx))
                .child(Empty::new("review-none", IconName::FileDiff, text("review.none")))
                .into_any_element(),
            (ChangesRead::Read(files), Some(state)) => self.read(&files, &state, cx),
            _ => Label::secondary(text("review.reading"))
                .id("review-reading")
                .into_any_element(),
        };
        div()
            .id("review")
            .test_support()
            .role(Role::Region)
            .aria_label(text("review.label"))
            .track_focus(&self.focus)
            .size_full()
            .child(body)
    }
}

impl Focusable for ReviewPage {
    /// What takes the keys: the change once it is shown, the page until then.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (self.model.read(cx).changes(), &self.changes) {
            (ChangesRead::Read(files), Some(changes)) if !files.changes.files.is_empty() => changes.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl ReviewPage {
    /// What says that a link points at something the review does not have, over the changes.
    fn render_missing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missing = self.missing(cx)?;
        Some(div().px(Space::Md).pt(Space::Md).child(missing).into_any_element())
    }

    /// The review read: its files at the left, what is said, the change.
    fn read(&self, files: &ReviewFiles, state: &Entity<ReviewDiffState>, cx: &mut Context<Self>) -> AnyElement {
        let alert = |id: &'static str, variant, said: String| {
            div()
                .id(id)
                .test_support()
                .role(Role::Alert)
                .aria_label(said.clone())
                .px(Space::Md)
                .pt(Space::Md)
                .child(Alert::new(ElementId::Name(format!("{id}-alert").into()), variant, said))
        };
        let left_out = files.changes.files_left_out.map(|left_out| {
            let shown = files.changes.files.len();
            let said = left_out
                .total
                .map_or_else(
                    || rust_i18n::t!("review.left_out", shown = shown),
                    |total| rust_i18n::t!("review.left_out_of", shown = shown, total = total),
                )
                .into_owned();
            alert("review-left-out", AlertVariant::Warning, said)
        });
        // A write that failed (the review refused): said above the changes.
        let said = self
            .said
            .clone()
            .map(|said| alert("review-said", AlertVariant::Destructive, said.to_string()));
        let missing = self.render_missing(cx);
        let diff = self.changes(state, files, cx);
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .w(Width::Side)
                    .flex_shrink_0()
                    .h_full()
                    .p(Space::Md)
                    .flex()
                    .flex_col()
                    .child(FileTree::new("review-files", &self.tree, file_tree_labels()).flex_1()),
            )
            .child(Separator::vertical())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(missing)
                    .children(said)
                    .children(left_out)
                    .child(div().flex_1().min_h_0().child(diff)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_name_is_after_its_last_slash() {
        assert_eq!(file_name("src/runtime/task.rs"), "task.rs");
        assert_eq!(file_name("README.md"), "README.md");
    }

    #[test]
    fn a_run_of_commits_is_read_as_its_range() {
        let shas: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).to_vec();
        assert_eq!(range_of(&CommitSelection::All, &shas), ChangeRange::All);
        let range = |first: &str, last: &str| ChangeRange::Commits {
            first: first.into(),
            last: last.into(),
        };
        assert_eq!(
            range_of(&CommitSelection::Range { first: 1, last: 1 }, &shas),
            range("b", "b")
        );
        assert_eq!(
            range_of(&CommitSelection::Range { first: 0, last: 2 }, &shas),
            range("a", "c")
        );
        assert_eq!(
            range_of(&CommitSelection::Range { first: 0, last: 3 }, &shas),
            ChangeRange::All
        );
    }
}
