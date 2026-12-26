//! What a link pointed at in a review (#1091): a file, one commit, a comment on the code. It is
//! brought there as soon as the review shows it, and said not to be there only once the review
//! was read since the link was followed.
//!
//! It is the page's own, never stored: following a link is no choice of the user's about the
//! threads folded nor the files viewed.

use std::collections::HashSet;

use gargouille_model::{ChangeRange, ItemLink, LinkTarget};
use gargouille_ui::{Highlight, Hint, ReviewLine, ReviewPlace};
use gpui_kit::{Context, Focusable as _, SharedString, Window};

use super::{ReviewPage, thread_element};
use crate::common::words::text;
use crate::parts::pointed::not_here;
use crate::state::ChangesRead;

/// What links pointed at in the review.
#[derive(Default)]
pub(super) struct Pointed {
    /// The last link followed, when it points at something to find in the review; `None` once the
    /// review alone is asked for.
    followed: Option<Followed>,
    /// The threads links opened, by their element's id: open until the user folds them, those
    /// pointed at before the last included, so nothing read closes by itself.
    pub(super) opened: HashSet<SharedString>,
    /// The file last opened, by a link or from the files at the left, unfolded though it is
    /// viewed: until the user marks it viewed again.
    pub(super) unfolded: Option<String>,
}

/// A link followed.
struct Followed {
    link: ItemLink,
    place: Place,
    search: Search,
}

/// What a link points at in the review.
#[derive(Clone)]
enum Place {
    /// The file with this anchor.
    File(String),
    /// The commit whose id starts so, reviewed alone.
    Commit(String),
    /// A comment on the code, by its [`Comment::id`](gargouille_model::Comment::id).
    Comment { id: String, highlight: Highlight },
}

/// Where looking for what a link points at is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Search {
    /// In the review as it was read before the link was followed: it may have changed since.
    Known,
    /// In the review being read, or read, since.
    Read,
    /// The review shows it, or did: it is the user's from then on.
    Found,
    /// The review, read since, does not have it.
    Missing,
}

impl ReviewPage {
    /// Shows what `link` points at in the review: its file, its commit alone, or its comment, at
    /// once or as soon as the review is read; said not to be there once the review was read
    /// without it. The same link again does it again. The review takes the keys. The review alone
    /// (`None`) moves nothing: nothing is pointed at anymore.
    pub fn point_at(&mut self, link: Option<&ItemLink>, window: &mut Window, cx: &mut Context<Self>) {
        self.pointed.followed = None;
        cx.notify();
        let Some(link) = link else { return };
        window.focus(&self.focus_handle(cx), cx);
        let place = match &link.target {
            Some(LinkTarget::File(anchor)) => Place::File(anchor.clone()),
            Some(LinkTarget::Commit(sha)) => Place::Commit(sha.clone()),
            // One of the conversation's comes here once it was not found there: it may be on the
            // code (`SourceKind::may_be_on_code`).
            Some(LinkTarget::CodeComment(id) | LinkTarget::Comment(id)) => Place::Comment {
                id: id.clone(),
                highlight: Highlight::new(),
            },
            Some(LinkTarget::Files) => {
                self.model.update(cx, |model, cx| model.cover(ChangeRange::All, cx));
                return;
            }
            // There is no page of the commits: the review as it is, whose picker lists them.
            Some(LinkTarget::Commits | LinkTarget::Review(_)) | None => {
                let range = self.model.read(cx).range().clone();
                self.model.update(cx, |model, cx| model.cover(range, cx));
                return;
            }
        };
        // Read again when it could not be, or it would only be looked for in what is shown.
        if let Place::Commit(sha) = &place
            && let Some(range) = self.commit_alone(sha, cx)
        {
            self.model.update(cx, |model, cx| model.cover(range, cx));
        }
        self.pointed.followed = Some(Followed {
            link: link.clone(),
            place,
            search: Search::Known,
        });
        self.find_pointed(window, cx);
    }

    /// Looks for what the last link followed points at, in the review as it is now: when it was
    /// followed, then each time the review changes until it is found, or known not to be there.
    pub(super) fn find_pointed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Followed { place, search, .. }) = &self.pointed.followed else {
            return;
        };
        let (place, search) = (place.clone(), *search);
        let read = matches!(self.model.read(cx).changes(), ChangesRead::Read(_));
        match search {
            Search::Found | Search::Missing => return,
            // On its way, or it failed: the page says why, and looks again once retried.
            Search::Read if !read => return,
            Search::Read | Search::Known => {}
        }
        let found = match &place {
            Place::Commit(sha) => match self.commit_alone(sha, cx) {
                Some(range) if *self.model.read(cx).range() != range => {
                    self.model.update(cx, |model, cx| model.cover(range, cx));
                    return;
                }
                Some(_) => match self.model.read(cx).changes() {
                    ChangesRead::Read(_) => true,
                    // Gone since the commits were read.
                    ChangesRead::Failed { gone: true, .. } => false,
                    // Out of reach: the page says why, and looks again once retried.
                    ChangesRead::Reading | ChangesRead::Failed { gone: false, .. } => return,
                },
                None => false,
            },
            Place::File(_) | Place::Comment { .. } => {
                read && *self.model.read(cx).range() == ChangeRange::All && self.show_place(&place, window, cx)
            }
        };
        let search = match search {
            _ if found => Search::Found,
            Search::Read => Search::Missing,
            _ => {
                // Joining the read in flight, as when the review was just opened.
                self.model.update(cx, |model, cx| model.read_all(cx));
                Search::Read
            }
        };
        if let Some(followed) = &mut self.pointed.followed {
            followed.search = search;
        }
        cx.notify();
    }

    /// The range covering alone the commit whose id starts with `sha`, among those last read;
    /// `None` when none does, or several.
    fn commit_alone(&self, sha: &str, cx: &Context<Self>) -> Option<ChangeRange> {
        let commits = self.model.read(cx).commits();
        let mut named = commits.iter().filter(|commit| commit.sha.starts_with(sha));
        let commit = named.next().filter(|_| named.next().is_none())?;
        Some(ChangeRange::Commits {
            first: commit.sha.clone(),
            last: commit.sha.clone(),
        })
    }

    /// Brings `place` into view in the change read; whether the change has it.
    fn show_place(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // The change as read now, not yet followed when it was just read.
        self.follow(cx);
        let Some(files) = self.shown.clone() else { return false };
        // The user is elsewhere (another tab, a dialog): they keep the keys.
        let elsewhere = window
            .focused(cx)
            .filter(|_| !self.focus.contains_focused(window, cx) && !self.focus_handle(cx).is_focused(window));
        let shown = match place {
            Place::File(anchor) => {
                let key = self.key(cx);
                let mut paths = files.changes.files.iter().map(|file| &file.path);
                paths
                    .find(|path| self.engine.file_anchor(&key, path).as_ref() == Some(anchor))
                    .is_some_and(|path| {
                        let opened = self.open_file(path, window, cx);
                        if opened {
                            self.tree.update(cx, |tree, cx| tree.select(path, cx));
                        }
                        opened
                    })
            }
            Place::Comment { id, .. } => {
                let threads = files.changes.threads.iter().zip(&files.thread_lines);
                threads
                    .into_iter()
                    .find(|(thread, _)| thread.comments.iter().any(|comment| comment.id == *id))
                    .is_some_and(|(thread, line)| {
                        let at = match line {
                            Some(line) => ReviewPlace::Line(ReviewLine::new(thread.path.clone(), thread.side, *line)),
                            None => ReviewPlace::File(thread.path.clone().into()),
                        };
                        let element = thread_element(&thread.id);
                        let shown = self.changes.as_ref().is_some_and(|changes| {
                            changes.update(cx, |changes, cx| {
                                changes.scroll_to_thread(element.clone(), &at, window, cx)
                            })
                        });
                        if shown {
                            self.pointed.opened.insert(element);
                            self.pointed.unfolded = Some(thread.path.clone());
                        }
                        shown
                    })
            }
            Place::Commit(_) => false,
        };
        if let Some(elsewhere) = elsewhere {
            window.focus(&elsewhere, cx);
        }
        shown
    }

    /// Whether the review, as read, has the comment `id` on the code.
    #[must_use]
    pub fn has_comment(&self, id: &str) -> bool {
        self.shown
            .iter()
            .flat_map(|files| &files.changes.threads)
            .any(|thread| thread.comments.iter().any(|comment| comment.id == id))
    }

    /// The user chose the commits covered: what a link pointed at no longer matters.
    pub(super) fn choose_range(&mut self, range: ChangeRange, cx: &mut Context<Self>) {
        self.pointed.followed = None;
        self.model.update(cx, |model, cx| model.set_range(range, cx));
        cx.notify();
    }

    /// The comment pointed at: its id, its highlight, and what says it to assistive technology.
    pub(super) fn comment_pointed_at(&self) -> Option<(String, Highlight, SharedString)> {
        match &self.pointed.followed.as_ref()?.place {
            Place::Comment { id, highlight } => Some((id.clone(), highlight.clone(), text("item.pointed.comment"))),
            Place::File(_) | Place::Commit(_) => None,
        }
    }

    /// What says that the review read does not have what the last link points at, with the link to
    /// open; nothing while it is looked for.
    pub(super) fn missing(&self, cx: &mut Context<Self>) -> Option<Hint> {
        let followed = self.pointed.followed.as_ref()?;
        if followed.search != Search::Missing {
            return None;
        }
        let said = match &followed.place {
            Place::File(_) => "review.pointed.file_missing",
            Place::Commit(_) => "review.pointed.commit_missing",
            Place::Comment { .. } => "review.pointed.comment_missing",
        };
        Some(not_here(
            "review-pointed-missing",
            text(said),
            &followed.link,
            cx.listener(|page, _, window, cx| page.point_at(None, window, cx)),
        ))
    }
}
