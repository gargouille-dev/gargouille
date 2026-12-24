//! The comments on a line or a file of a change: a thread posted, or your comment not sent yet.
//! It folds to one line; its comments carry their reactions where the forge has them.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, StyledExt as _, ThemeStyled as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ElementId, FontWeight, Pixels, Role, SharedString, StyleRefinement, TestSupportExt as _, Window,
    canvas, div,
};

use super::child;
use gargouille_model::Reaction;

use super::reactions::{ReactionCount, Reactions, ReactionsLabels};
use crate::keyboard;
use crate::theme::ActiveSurfaces as _;
use crate::tokens::{ControlSize, Radius, Space, Typography, TypographyExt as _};
use crate::{Button, ButtonVariant, Comment, Icon, IconName, IconSize, IconTone, Label, Tag, TagVariant};

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
type ToggleHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;
type ReactHandler = Rc<dyn Fn(&usize, &Reaction, &mut Window, &mut App)>;

/// How a folded [`ReviewThread`] reads, given its label and how many replies it has
/// ([`ReviewThreadLabels::folded`]).
pub type FoldedLabel = Rc<dyn Fn(&str, usize) -> SharedString>;

/// The words of a [`ReviewThread`], translated by its owner: counts too, so each language says
/// them its own way.
#[derive(Clone)]
pub struct ReviewThreadLabels {
    /// Your comment not sent yet: beside your name, on its folded head, and read with the
    /// thread: "Pending".
    pub pending: SharedString,
    /// A thread resolved, on its head: "Resolved".
    pub resolved: SharedString,
    /// "Reply".
    pub reply: SharedString,
    /// "Resolve".
    pub resolve: SharedString,
    /// What Resolve becomes on a thread resolved: "Unresolve".
    pub unresolve: SharedString,
    /// "Edit".
    pub edit: SharedString,
    /// "Delete".
    pub delete: SharedString,
    /// Open, how many comments it has: "1 comment", "5 comments".
    pub comments: Rc<dyn Fn(usize) -> SharedString>,
    /// Folded, how many replies it has: "1 reply", "4 replies".
    pub replies: Rc<dyn Fn(usize) -> SharedString>,
    /// The replies not shown, a button: "1 more reply", "3 more replies".
    pub more_replies: Rc<dyn Fn(usize) -> SharedString>,
    /// Its head folded, read: given its label and how many replies it has, "Thread on
    /// local.rs line 1113, folded: 4 replies".
    pub folded: FoldedLabel,
}

impl std::fmt::Debug for ReviewThreadLabels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewThreadLabels")
            .field("pending", &self.pending)
            .field("resolved", &self.resolved)
            .finish_non_exhaustive()
    }
}

/// Where a thread stands: posted and open, posted and resolved, or yours not sent yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Open,
    Resolved,
    Pending,
}

/// The comments on a line or a file of a change: a thread already posted (Reply, Resolve), or
/// your comment not sent yet, part of the review you are writing (Edit, Delete; a warning border
/// and "Pending" beside your name).
///
/// Its head folds it to one line (who started it, how it starts, how many replies) and opens it
/// again: a click, or Enter or Space on it, a tab stop. Where its source has reactions
/// ([`ReviewThread::reactions`]), each posted comment shows them and a button to add one.
///
/// The comment pointed at ([`Comment::highlighted`]) shows its highlight in it; folded, the
/// thread's one line shows it in the comment's place.
#[derive(IntoElement)]
pub struct ReviewThread {
    id: ElementId,
    label: SharedString,
    labels: ReviewThreadLabels,
    status: Status,
    collapsed: bool,
    excerpt: Option<SharedString>,
    comments: Vec<(Comment, Vec<ReactionCount>)>,
    reactions: Option<(&'static [Reaction], ReactionsLabels)>,
    picker_open: Option<usize>,
    hidden: usize,
    on_show: Option<Handler>,
    on_toggle: Option<ToggleHandler>,
    on_react: Option<ReactHandler>,
    on_reply: Option<Handler>,
    on_resolve: Option<Handler>,
    on_edit: Option<Handler>,
    on_delete: Option<Handler>,
    pointed_at: Option<PointedAt>,
    style: StyleRefinement,
}

/// Where a thread, as it is laid out, puts the comment pointed at: nowhere when it draws none.
pub(super) type PointedAt = Rc<Cell<Option<Bounds<Pixels>>>>;

impl ReviewThread {
    /// A thread posted, in the words of `labels`; `label` says where for assistive technology
    /// ("Thread on local.rs line 1113").
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, labels: ReviewThreadLabels) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            labels,
            status: Status::Open,
            collapsed: false,
            excerpt: None,
            comments: Vec::new(),
            reactions: None,
            picker_open: None,
            hidden: 0,
            on_show: None,
            on_toggle: None,
            on_react: None,
            on_reply: None,
            on_resolve: None,
            on_edit: None,
            on_delete: None,
            pointed_at: None,
            style: StyleRefinement::default(),
        }
    }

    /// Your comment `comment`, not sent yet: it reads [`ReviewThreadLabels::pending`] beside
    /// your name.
    pub fn pending(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        comment: Comment,
        labels: ReviewThreadLabels,
    ) -> Self {
        Self {
            status: Status::Pending,
            comments: vec![(comment.role(labels.pending.clone()), Vec::new())],
            ..Self::new(id, label, labels)
        }
    }

    /// Adds a comment, in order; repeat for several.
    #[must_use]
    pub fn comment(self, comment: Comment) -> Self {
        self.comment_reactions(comment, [])
    }

    /// Adds a comment and the reactions given to it.
    #[must_use]
    pub fn comment_reactions(mut self, comment: Comment, reactions: impl IntoIterator<Item = ReactionCount>) -> Self {
        self.comments.push((comment, reactions.into_iter().collect()));
        self
    }

    /// The reactions its source offers ([`SourceIdentity::reactions`](gargouille_model::SourceIdentity)):
    /// GitHub's eight, GitLab's own, in the words of `labels`. A source with none shows none.
    #[must_use]
    pub fn reactions(mut self, choices: &'static [Reaction], labels: ReactionsLabels) -> Self {
        self.reactions = Some((choices, labels));
        self
    }

    /// The choice of reactions open on the comment at `index` when first drawn.
    #[must_use]
    pub fn picker_open(mut self, index: usize) -> Self {
        self.picker_open = Some(index);
        self
    }

    /// What giving or taking back your reaction does, given the comment's index.
    #[must_use]
    pub fn on_react(mut self, handler: impl Fn(&usize, &Reaction, &mut Window, &mut App) + 'static) -> Self {
        self.on_react = Some(Rc::new(handler));
        self
    }

    /// How its first comment starts, plain: what it reads folded. From a Markdown body,
    /// [`Markdown::excerpt`](crate::Markdown::excerpt) gives it.
    #[must_use]
    pub fn excerpt(mut self, excerpt: impl Into<SharedString>) -> Self {
        self.excerpt = Some(excerpt.into());
        self
    }

    /// Resolved: it reads so, and Resolve becomes Unresolve.
    #[must_use]
    pub fn resolved(mut self, resolved: bool) -> Self {
        if self.status != Status::Pending {
            self.status = if resolved { Status::Resolved } else { Status::Open };
        }
        self
    }

    /// Folded to one line.
    #[must_use]
    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    /// What folding or opening it does, given whether it is folded now; without, its head does
    /// not fold it.
    #[must_use]
    pub fn on_toggle(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    /// Replies not shown (`count`), and what showing them does.
    #[must_use]
    pub fn hidden_replies(mut self, count: usize, on_show: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.hidden = count;
        self.on_show = Some(Rc::new(on_show));
        self
    }

    /// What Reply does: a posted thread shows it.
    #[must_use]
    pub fn on_reply(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reply = Some(Rc::new(handler));
        self
    }

    /// What Resolve (or Unresolve) does: a posted thread shows it.
    #[must_use]
    pub fn on_resolve(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_resolve = Some(Rc::new(handler));
        self
    }

    /// What Edit does: a pending comment shows it.
    #[must_use]
    pub fn on_edit(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_edit = Some(Rc::new(handler));
        self
    }

    /// What Delete does: a pending comment shows it.
    #[must_use]
    pub fn on_delete(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_delete = Some(Rc::new(handler));
        self
    }

    /// Its element's id.
    pub(super) fn id(&self) -> &ElementId {
        &self.id
    }

    /// Has it put in `place`, each time it is laid out, where its comment pointed at
    /// ([`Comment::highlighted`]) is: for what scrolls the thread to bring that comment into view.
    pub(super) fn pointed_at(mut self, place: PointedAt) -> Self {
        self.pointed_at = Some(place);
        self
    }

    fn is_pending(&self) -> bool {
        self.status == Status::Pending
    }

    fn is_resolved(&self) -> bool {
        self.status == Status::Resolved
    }

    /// How many replies it has: the comments after the first, shown or not.
    fn replies(&self) -> usize {
        self.comments.len().saturating_sub(1) + self.hidden
    }
}

impl Styled for ReviewThread {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for ReviewThread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewThread")
            .field("id", &self.id)
            .field("status", &self.status)
            .field("collapsed", &self.collapsed)
            .finish_non_exhaustive()
    }
}

/// A small button of a thread, when it does something.
fn action(
    id: &ElementId,
    part: &'static str,
    label: &SharedString,
    variant: ButtonVariant,
    handler: Option<Handler>,
) -> Option<Button> {
    handler.map(|handler| {
        Button::new(child(id, part), label.clone())
            .variant(variant)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| handler(window, cx))
    })
}

impl ReviewThread {
    /// Its buttons: Edit and Delete on yours not sent yet, else Reply and Resolve (Unresolve);
    /// each when it does something.
    fn actions(&mut self, id: &ElementId) -> [Option<Button>; 2] {
        let labels = &self.labels;
        if self.is_pending() {
            [
                action(id, "edit", &labels.edit, ButtonVariant::Ghost, self.on_edit.take()),
                action(
                    id,
                    "delete",
                    &labels.delete,
                    ButtonVariant::Ghost,
                    self.on_delete.take(),
                ),
            ]
        } else {
            [
                action(id, "reply", &labels.reply, ButtonVariant::Outline, self.on_reply.take()),
                action(
                    id,
                    "resolve",
                    if self.is_resolved() {
                        &labels.unresolve
                    } else {
                        &labels.resolve
                    },
                    ButtonVariant::Ghost,
                    self.on_resolve.take(),
                ),
            ]
        }
    }

    /// Folded, the name of who started it in its head: it gives way to the tags and count after
    /// it, kept whole (#883); whole in its tooltip while cut, to the keyboard on the head too.
    fn head_author(
        &self,
        author: &SharedString,
        keyboard: bool,
        escape: Option<crate::overlays::Escape>,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui_kit::AnyElement {
        let cut = crate::display::CutText::new(child(&self.id, "head-author"), author.clone());
        let cut = match escape {
            Some(escape) => cut.keyboard(keyboard, escape),
            None => cut,
        };
        cut.label(
            |id| {
                Label::new(author.clone())
                    .id(id)
                    .typography(Typography::Sm)
                    .font_weight(FontWeight::SEMIBOLD)
            },
            window,
            cx,
        )
    }

    /// Folded, its one line stands for its comments: for the one pointed at too, its highlight and
    /// what says it. Open, that comment shows them itself.
    fn head_highlight(&self) -> Option<(crate::Highlight, SharedString)> {
        self.comments
            .iter()
            .filter(|_| self.collapsed)
            .find_map(|(comment, _)| comment.highlight().cloned())
    }

    /// Its head: a chevron, then folded who and what and how many replies, open how many
    /// comments; Resolved when it is.
    fn head(&self, window: &mut Window, cx: &mut App) -> gpui_kit::AnyElement {
        let id = child(&self.id, "head");
        let collapsed = self.collapsed;
        let author = self.comments.first().map(|(comment, _)| comment.author().clone());
        let pointed = self.head_highlight().map(|(_, description)| description);
        let replies = self.replies();
        let said = if collapsed {
            (self.labels.folded)(&self.label, replies)
        } else {
            self.label.clone()
        };
        // A tab stop with a handler: a click, Enter or Space (gpui's click) folds or opens it.
        let stop = self.on_toggle.as_ref().map(|_| keyboard::tab_stop(&id, window, cx));
        let ring = stop.as_ref().is_some_and(|(_, ring)| *ring);
        // A tab stop, the head holds the keys: its Escape hides the cut name's tooltip.
        let escape = stop.as_ref().map(|_| {
            let escape = window
                .use_keyed_state((id.clone(), "escape"), cx, |_, _| crate::overlays::Escape::default())
                .read(cx)
                .clone();
            escape.frame();
            escape
        });
        let keys = escape.clone();
        let author = author
            .filter(|_| collapsed)
            .map(|author| self.head_author(&author, ring, escape, window, cx));
        let head = div()
            .id(id.clone())
            .test_support()
            .when_some(keys, |head, keys| {
                head.on_key_down(move |event, window, cx| keys.on_key(event, window, cx))
            })
            .role(Role::Button)
            .aria_label(said)
            .when_some(pointed, StatefulInteractiveElement::aria_description)
            .aria_expanded(!collapsed)
            .flex()
            .items_center()
            .gap(Space::Sm)
            .min_w_0()
            .rounded(Radius::Md.get(cx))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .size(IconSize::Sm)
                .tone(IconTone::Muted),
            )
            .when(collapsed, |head| {
                head.children(author).children(self.excerpt.clone().map(|excerpt| {
                    Label::secondary(excerpt)
                        .id(child(&self.id, "head-excerpt"))
                        .typography(Typography::Sm)
                        .truncate()
                        .min_w_0()
                        .flex_1()
                }))
            })
            .when(!collapsed, |head| head.child(div().flex_1()))
            // Open, the comment itself reads "Pending".
            .when(self.is_pending() && collapsed, |head| {
                head.child(
                    Tag::new(child(&self.id, "head-pending"), self.labels.pending.clone())
                        .variant(TagVariant::Warning)
                        .size(ControlSize::Sm)
                        .flex_shrink_0(),
                )
            })
            .when(self.is_resolved(), |head| {
                head.child(
                    Tag::new(child(&self.id, "head-resolved"), self.labels.resolved.clone())
                        .variant(TagVariant::Success)
                        .size(ControlSize::Sm)
                        .flex_shrink_0(),
                )
            })
            .when(replies > 0 || !collapsed, |head| {
                let count = if collapsed {
                    (self.labels.replies)(replies)
                } else {
                    (self.labels.comments)(self.comments.len() + self.hidden)
                };
                head.child(
                    Label::secondary(count)
                        .id(child(&self.id, "head-count"))
                        .typography(Typography::Xs)
                        .flex_shrink_0(),
                )
            });
        match self.on_toggle.clone().zip(stop) {
            Some((handler, (focus, ring))) => {
                let hover = cx.theme().list_hover;
                head.track_focus(&focus)
                    .cursor_pointer()
                    .hover(move |head| head.bg(hover))
                    .when(ring, |head| head.focus_ring_style(window, cx))
                    .on_click(move |_, window, cx| handler(&!collapsed, window, cx))
                    .into_any_element()
            }
            None => head.into_any_element(),
        }
    }
}

impl RenderOnce for ReviewThread {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let head = self.head(window, cx);
        let tint = self
            .head_highlight()
            .and_then(|(highlight, _)| highlight.under(&child(&self.id, "head"), window, cx));
        let theme = cx.theme();
        let border = if self.is_pending() { theme.warning } else { theme.border };
        let id = self.id.clone();
        let collapsed = self.collapsed;
        let hidden = (self.hidden > 0 && !collapsed).then(|| {
            let handler = self.on_show.clone();
            div().flex().child(
                Button::new(child(&id, "more"), (self.labels.more_replies)(self.hidden))
                    .variant(ButtonVariant::Link)
                    .size(ControlSize::Sm)
                    .on_click(move |_, window, cx| {
                        if let Some(handler) = &handler {
                            handler(window, cx);
                        }
                    }),
            )
        });
        let actions = self.actions(&id);
        let has_actions = actions.iter().any(Option::is_some);
        // Reactions on what was posted, where the forge has them.
        let reactions = self
            .reactions
            .take()
            .filter(|(choices, _)| !choices.is_empty() && !self.is_pending());
        let (picker_open, on_react) = (self.picker_open, self.on_react.clone());
        let pointed = self
            .comments
            .iter()
            .position(|(comment, _)| comment.highlight().is_some())
            .zip(self.pointed_at.take());
        let comments: Vec<_> = std::mem::take(&mut self.comments)
            .into_iter()
            .enumerate()
            .map(|(at, (comment, counts))| {
                let comment = comment.size(ControlSize::Sm);
                let Some((choices, labels)) = &reactions else {
                    return comment;
                };
                let handler = on_react.clone();
                comment.footer(
                    Reactions::new(child(&id, format!("reactions-{at}")), choices, labels.clone())
                        .counts(counts)
                        .default_open(picker_open == Some(at))
                        .on_react(move |reaction, window, cx| {
                            if let Some(handler) = &handler {
                                handler(&at, reaction, window, cx);
                            }
                        }),
                )
            })
            .enumerate()
            .map(|(at, comment)| match &pointed {
                Some((pointed, place)) if *pointed == at => placed(comment, place.clone()),
                _ => comment.into_any_element(),
            })
            .collect();
        div()
            .id(id.clone())
            .test_support()
            .role(Role::Group)
            .aria_label(self.label.clone())
            .when(self.is_pending(), |thread| {
                thread.aria_description(self.labels.pending.clone())
            })
            .mx(Space::Md)
            .my(Space::Sm)
            .p(if collapsed { Space::Sm } else { Space::Md })
            .flex()
            .flex_col()
            .gap(if self.is_pending() { Space::Sm } else { Space::Md })
            .rounded(Radius::Lg.get(cx))
            .border_1()
            .border_color(border)
            .bg(cx.surfaces().island)
            .font_family(theme.font_family.clone())
            // Under the head, whose own hover and focus show over it.
            .child(div().children(tint).child(head))
            .when(!collapsed, |thread| {
                thread.children(comments).children(hidden).when(has_actions, |thread| {
                    thread.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Space::Sm)
                            .children(actions.into_iter().flatten()),
                    )
                })
            })
            .refine_style(&self.style)
    }
}

/// `comment`, laid out and drawn as alone, its bounds put in `place`.
fn placed(comment: Comment, place: PointedAt) -> gpui_kit::AnyElement {
    div()
        .child(comment)
        .child(
            canvas(move |bounds, _, _| place.set(Some(bounds)), |_, (), _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .into_any_element()
}
