//! What a link pointed at in the item a panel shows (#1090): the comment brought to the margin's
//! top on a tint, opened and whole, or said not to be there.
//!
//! It is the panel's own, for as long as its tab shows the item: never stored. Following a link
//! is no choice of the user's about the folds kept, so a comment opened by one is open here only.

use std::collections::HashSet;

use gargouille_model::{ItemLink, ItemRef, LinkTarget, Timestamp};
use gargouille_ui::tokens::{Space, Tone};
use gargouille_ui::{Highlight, IconName, RegionScroll};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, ElementId, EventEmitter, SharedString, Task, div};

use super::ItemPanel;
use crate::common::words::text;
use crate::parts::pointed::not_here;

/// What links pointed at in the item, and the scroll that brings it into view.
#[derive(Default)]
pub(super) struct Pointed {
    /// What the last link followed points at; `None` once the item alone is asked for.
    comment: Option<PointedComment>,
    /// The comments links opened, by id: open until the user folds them, the ones pointed at before
    /// the last included, so nothing read closes by itself.
    pub(super) opened: HashSet<String>,
    /// The one of them drawn whole, the last: one at most, as a comment may be very long. It stays
    /// so once the item alone is asked for, which moves nothing.
    pub(super) whole: Option<String>,
    /// Whether the user folded the discussion: a comment pointed at opens it again.
    pub(super) discussion_folded: bool,
    /// The margin's scroll while it shows this panel.
    pub(super) scroll: RegionScroll,
}

/// A comment of the conversation, or a review, a link points at.
struct PointedComment {
    link: ItemLink,
    /// Its [`Comment::id`](gargouille_model::Comment::id).
    id: String,
    /// A review rather than a comment.
    review: bool,
    highlight: Highlight,
    search: Search,
}

/// Where looking for the comment is.
enum Search {
    /// Not begun: the link was just followed.
    Followed,
    /// The copy kept of the item has it; the read opening the item, still on its way, may not.
    Kept,
    /// The item, as read from its source, has it, or did: it is the user's from then on.
    Found,
    /// The item is being read from its source.
    Reading(#[expect(dead_code, reason = "held: dropped, its answer is")] Task<()>),
    /// The item was read since the link was followed: its conversation does not have it. One that
    /// may be on the code is then the review's to find ([`OnTheCode`]).
    Read,
    /// The item could not be read, and why.
    Failed(SharedString),
}

/// The comment this link points at is on the code, as the item's conversation says of it, or may be
/// (`SourceKind::may_be_on_code`) and is not in that conversation: its review is to be opened there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnTheCode(pub ItemLink);

impl EventEmitter<OnTheCode> for ItemPanel {}

/// A comment pointed at, as the discussion draws it.
pub(super) struct Mark {
    pub(super) id: String,
    /// What it is, said to assistive technology.
    said: SharedString,
    highlight: Highlight,
    scroll: RegionScroll,
}

impl Mark {
    /// `comment` on its tint, where the margin's scroll finds it.
    pub(super) fn on(&self, comment: gargouille_ui::Comment) -> AnyElement {
        self.scroll.target(
            target(&self.id),
            comment.highlighted(&self.highlight, self.said.clone()),
        )
    }
}

/// What the scroll names comment `id`, by its source's id.
fn target(id: &str) -> ElementId {
    ElementId::Name(id.to_owned().into())
}

impl ItemPanel {
    /// The margin's scroll while it shows this panel: each keeps its own place.
    #[must_use]
    pub fn scroll(&self) -> &RegionScroll {
        &self.pointed.scroll
    }

    /// Shows what `link` points at in the item: its comment or its review at the margin's top,
    /// open, whole, on a tint, as soon as the item has it; said not to be there once the item
    /// was read again without it. The same link again does it again. The item alone (`None`, a
    /// link to it or to what its conversation does not hold) moves nothing: nothing is pointed at
    /// anymore.
    pub fn point_at(&mut self, link: Option<&ItemLink>, cx: &mut Context<Self>) {
        let comment = link.and_then(|link| {
            let (id, review) = match link.target.as_ref()? {
                LinkTarget::Comment(id) => (id, false),
                LinkTarget::Review(id) => (id, true),
                // The code review's, not the conversation's.
                LinkTarget::CodeComment(_)
                | LinkTarget::Files
                | LinkTarget::File(_)
                | LinkTarget::Commit(_)
                | LinkTarget::Commits => return None,
            };
            Some(PointedComment {
                link: link.clone(),
                id: id.clone(),
                review,
                highlight: Highlight::new(),
                search: Search::Followed,
            })
        });
        if let Some(comment) = &comment {
            self.pointed.opened.insert(comment.id.clone());
            self.pointed.whole = Some(comment.id.clone());
            self.pointed.scroll.reveal(target(&comment.id));
            self.pointed.discussion_folded = false;
        }
        self.pointed.comment = comment;
        self.reshow(cx);
        cx.notify();
    }

    /// After the item shown changed: the comment pointed at is drawn even when it came while the
    /// discussion was read, with those that came with it; when the item does not have it, it is
    /// looked for at its source, once. Found there, it is not looked for anymore, though it goes.
    pub(super) fn find_pointed(&mut self, cx: &Context<Self>) {
        let Some(pointed) = &self.pointed.comment else { return };
        let fresh = self.model.read(cx).fresh();
        let search = match (self.said_at(&pointed.id), &pointed.search) {
            (_, Search::Found) => return,
            (Some(at), _) => {
                if self.comments_seen.is_some_and(|seen| at > seen) {
                    self.comments_seen = Some(self.newest_comment());
                }
                if fresh { Search::Found } else { Search::Kept }
            }
            (None, Search::Followed) => Search::Reading(self.read_for_pointed(cx)),
            // The read opening the item is over, and did not have it.
            (None, Search::Kept) if fresh => Search::Read,
            (None, Search::Kept | Search::Reading(_) | Search::Read | Search::Failed(_)) => return,
        };
        if let Some(pointed) = &mut self.pointed.comment {
            pointed.search = search;
        }
    }

    /// When the comment `id` was said, if the item as shown has it.
    fn said_at(&self, id: &str) -> Option<Timestamp> {
        self.comments()
            .find(|comment| comment.id == id)
            .map(|comment| comment.at)
    }

    /// Reads the item from its source (joining the read in flight, as when it was just opened),
    /// then says whether that went well, once what it read is shown.
    fn read_for_pointed(&self, cx: &Context<Self>) -> Task<()> {
        let key = self.model.read(cx).key().clone();
        let read = self.bridge.read(cx).engine().refresh_details(key);
        let bridge = self.bridge.downgrade();
        cx.spawn(async move |panel, cx| {
            let read = read.await;
            if let Ok(settled) = bridge.update(cx, |bridge, _| bridge.settled()) {
                let _ = settled.await;
            }
            // Another link followed meanwhile dropped this task with its search.
            let _ = panel.update(cx, |panel, cx| {
                if let Some(pointed) = &mut panel.pointed.comment {
                    pointed.search = match read {
                        Ok(()) => Search::Read,
                        Err(error) => Search::Failed(error.to_string().into()),
                    };
                    panel.hand_to_review(cx);
                    cx.notify();
                }
            });
        })
    }

    /// Hands the comment pointed at to the item's review, once its conversation says it is on the
    /// code, or is known not to have it and it may be there: while the panel is on screen only, or
    /// as it comes back there, never over what the user went to. It is no longer this panel's.
    pub(super) fn hand_to_review(&mut self, cx: &mut Context<Self>) {
        let on_the_code = self.watch.is_some()
            && self.pointed.comment.as_ref().is_some_and(|pointed| {
                let view = self.model.read(cx).view();
                matches!(pointed.link.key.item(), ItemRef::Change(_))
                    && view
                        .and_then(|view| super::is_on_code(view, &pointed.id))
                        .unwrap_or_else(|| {
                            matches!(pointed.search, Search::Read)
                                && self.bridge.read(cx).engine().may_be_on_code(&pointed.link)
                        })
            });
        if on_the_code && let Some(pointed) = self.pointed.comment.take() {
            cx.emit(OnTheCode(pointed.link));
        }
    }

    /// How the discussion draws the comment pointed at.
    pub(super) fn mark(&self) -> Option<Mark> {
        let pointed = self.pointed.comment.as_ref()?;
        Some(Mark {
            id: pointed.id.clone(),
            said: text(if pointed.review {
                "item.pointed.review"
            } else {
                "item.pointed.comment"
            }),
            highlight: pointed.highlight.clone(),
            scroll: self.pointed.scroll.clone(),
        })
    }

    /// `header`, and under it that the comment pointed at is not there, or could not be looked
    /// for, with its link to open; both then stand where the comment would, at the margin's top.
    pub(super) fn with_missing(&self, header: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        let Some(pointed) = self
            .pointed
            .comment
            .as_ref()
            .filter(|pointed| self.said_at(&pointed.id).is_none())
        else {
            return header.into_any_element();
        };
        let kind = if pointed.review { "review" } else { "comment" };
        let dismiss = cx.listener(|panel, _, _, cx| panel.point_at(None, cx));
        let note = |said: SharedString| not_here("item-pointed-missing", said, &pointed.link, dismiss);
        let hint = match &pointed.search {
            Search::Followed | Search::Kept | Search::Found | Search::Reading(_) => {
                return header.into_any_element();
            }
            Search::Read => note(text(&format!("item.pointed.{kind}_missing"))),
            Search::Failed(why) => {
                let said = rust_i18n::t!(&format!("item.pointed.{kind}_failed"), error = why).into_owned();
                note(said.into()).icon(IconName::CircleAlert).tone(Tone::Warning)
            }
        };
        self.pointed.scroll.target(
            target(&pointed.id),
            div().flex().flex_col().gap(Space::Lg).child(header).child(hint),
        )
    }

    /// The user's choice to fold comment `id` was kept: a link no longer holds it open.
    pub(super) fn release_opened(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.pointed.opened.remove(id) {
            self.pointed.whole.take_if(|whole| whole == id);
            self.reshow(cx);
            cx.notify();
        }
    }
}
