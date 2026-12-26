use gpui_kit::StyleRefinement;
use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, FontWeight, Hsla, Role, SharedString, TestSupportExt as _, Window, div};

use crate::Label;
use crate::overlays::MenuBuilder;
use crate::overlays::{Escape, Tip};
use crate::tokens::{ActiveDensity as _, Radius, Row, Space, Typography, TypographyExt as _};

/// A label of an item, as its forge colours it: a dot of its colour and its name, quiet enough
/// to sit on every row.
///
/// It is never wider than its line: a longer name is cut with an ellipsis, said whole as its
/// accessible name and, while cut, in a tooltip (`{id}-tip`).
#[derive(Debug, IntoElement)]
pub struct LabelTag {
    style: StyleRefinement,
    id: ElementId,
    name: SharedString,
    color: Hsla,
    show_tip: bool,
}

impl LabelTag {
    /// The label `name`, in `color` (the forge's, a value of the data).
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>, color: Hsla) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            name: name.into(),
            color,
            show_tip: false,
        }
    }

    /// Shows its tooltip as hover does, while its name is cut, without the pointer: for a story.
    #[must_use]
    pub fn show_tip(mut self, show: bool) -> Self {
        self.show_tip = show;
        self
    }
}

impl RenderOnce for LabelTag {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let theme = cx.theme();
        let (border, fg) = (theme.border, theme.muted_foreground);
        // The whole name's width on one line: its box drawn narrower, the name is cut and its
        // tooltip says it.
        let font_size = Typography::Xs.size().to_pixels(window.rem_size());
        let run = window.text_style().to_run(self.name.len());
        let whole = window
            .text_system()
            .shape_line(self.name.clone(), font_size, &[run], None)
            .width;
        let name = div().id((self.id.clone(), "name-box")).min_w_0().child(
            Label::new(self.name.clone())
                .id((self.id.clone(), "name"))
                .typography(Typography::Xs)
                .text_color(fg)
                .truncate(),
        );
        // Under the pointer only: the label takes no focus, and the keys of what holds it are
        // its owner's (#668).
        let escape = window
            .use_keyed_state((self.id.clone(), "escape"), cx, |_, _| Escape::default())
            .read(cx)
            .clone();
        let name = Tip::new(self.id.clone(), self.name.clone(), escape)
            .when_narrower_than(whole)
            .shown(self.show_tip)
            .wrap(name, window, cx);
        // Never shrunk by its neighbours, never wider than its line: a name longer than the line
        // is cut with an ellipsis, its dot whole.
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Label)
            .aria_label(self.name.clone())
            .flex_shrink_0()
            .max_w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Space::Xs)
            .px(Space::Sm)
            .rounded(Radius::Full.get(cx))
            .border_1()
            .border_color(border)
            .child(div().flex_shrink_0().size(Space::Sm).rounded_full().bg(self.color))
            .child(name))
        .refine_style(&style)
    }
}

impl Styled for LabelTag {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// When something happened, short ("2h"), with the full date as tooltip.
#[derive(Debug, IntoElement)]
pub struct RelativeTime {
    style: StyleRefinement,
    id: ElementId,
    short: SharedString,
    full: SharedString,
}

impl RelativeTime {
    /// `short` ("2h", "3 days ago"), and `full` ("2 December 2026, 14:03") as tooltip and
    /// accessible name; both already translated.
    pub fn new(id: impl Into<ElementId>, short: impl Into<SharedString>, full: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            short: short.into(),
            full: full.into(),
        }
    }

    /// When, in full: what it says to assistive technology.
    pub(crate) fn full(&self) -> SharedString {
        self.full.clone()
    }
}

impl RenderOnce for RelativeTime {
    fn render(mut self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let full = self.full.clone();
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Time)
            .aria_label(self.full)
            .flex_shrink_0()
            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            .child(
                Label::new(self.short)
                    .id((self.id, "short"))
                    .typography(Typography::Sm)
                    .muted(true),
            ))
        .refine_style(&style)
    }
}

impl Styled for RelativeTime {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// How a check ended, or that it has not yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    /// Passed.
    Success,
    /// Failed.
    Failure,
    /// Queued or running.
    Pending,
    /// Skipped or cancelled.
    Skipped,
}

/// The icon of a check in `state`, in its colour: the one place a check's state becomes a
/// picture.
pub(crate) fn check_icon(state: CheckState, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match state {
        CheckState::Success => (IconName::CircleCheck, theme.success),
        CheckState::Failure => (IconName::CircleX, theme.danger),
        CheckState::Pending => (IconName::LoaderCircle, theme.warning),
        CheckState::Skipped => (IconName::CircleSlash, theme.muted_foreground),
    }
}

/// The checks of a change, at a glance: the icon of how they stand and, when some failed, how
/// many; `label` says it in words ("4 checks failing"). On a row, beside a title.
#[derive(Debug, IntoElement)]
pub struct ChecksStatus {
    style: StyleRefinement,
    id: ElementId,
    state: CheckState,
    count: Option<u32>,
    label: SharedString,
}

impl ChecksStatus {
    /// Checks standing at `state` (`Failure`: some failed; `Pending`: running; `Success`: all
    /// passed), said `label`, its translation.
    pub fn new(id: impl Into<ElementId>, state: CheckState, label: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            state,
            count: None,
            label: label.into(),
        }
    }

    /// How many: shown after the icon ("4" failing).
    #[must_use]
    pub fn count(mut self, count: u32) -> Self {
        self.count = Some(count);
        self
    }

    /// What it says, in words.
    pub(crate) fn label(&self) -> SharedString {
        self.label.clone()
    }
}

impl RenderOnce for ChecksStatus {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);
        let (icon, color) = check_icon(self.state, cx);
        fact(
            self.id,
            self.label,
            Icon::new(icon).size(Space::Md).text_color(color),
            self.count,
            &style,
        )
    }
}

impl Styled for ChecksStatus {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// How many comments something has: a speech bubble and the count; `label` says it in words
/// ("5 comments"). Nothing at all at zero.
#[derive(Debug, IntoElement)]
pub struct CommentCount {
    style: StyleRefinement,
    id: ElementId,
    count: u32,
    label: SharedString,
}

impl CommentCount {
    /// `count` comments, said `label`, its translation.
    pub fn new(id: impl Into<ElementId>, count: u32, label: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            count,
            label: label.into(),
        }
    }
}

impl RenderOnce for CommentCount {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);
        if self.count == 0 {
            return div().into_any_element();
        }
        let icon = Icon::new(IconName::MessageSquare)
            .size(Space::Md)
            .text_color(cx.theme().muted_foreground);
        fact(self.id, self.label, icon, Some(self.count), &style)
    }
}

impl Styled for CommentCount {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// A fact as an icon and a count, named `label`: an image to assistive technology.
fn fact(id: ElementId, label: SharedString, icon: Icon, count: Option<u32>, style: &StyleRefinement) -> AnyElement {
    (div()
        .id(id.clone())
        .test_support()
        .role(Role::Image)
        .aria_label(label)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(Space::Xxs)
        .child(icon)
        .children(count.map(|count| {
            Label::new(SharedString::from(count.to_string()))
                .id((id, "count"))
                .typography(Typography::Xs)
                .muted(true)
        })))
    .refine_style(style)
    .into_any_element()
}

/// One check of a change: its state, its name, a detail ("2m 14s"), and what to do about it.
#[derive(IntoElement)]
pub struct CheckRow {
    style: StyleRefinement,
    id: ElementId,
    state: CheckState,
    name: SharedString,
    state_label: Option<SharedString>,
    detail: Option<SharedString>,
    trailing: Option<AnyElement>,
    steps: Vec<Segment>,
    on_click: Option<ClickHandler>,
    menu: Option<MenuBuilder>,
}

type ClickHandler = std::rc::Rc<dyn Fn(&gpui_kit::ClickEvent, &mut Window, &mut App)>;

/// One step of a check's job, as a segment of its bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    /// Done.
    Passed,
    /// Failed here.
    Failed,
    /// Skipped.
    Skipped,
    /// Running, this far against how long it usually takes (0 to 1).
    Running(f32),
    /// Not started.
    Waiting,
}

impl CheckRow {
    /// The check `name`, in `state`.
    pub fn new(id: impl Into<ElementId>, state: CheckState, name: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            state,
            name: name.into(),
            state_label: None,
            detail: None,
            trailing: None,
            steps: Vec::new(),
            on_click: None,
            menu: None,
        }
    }

    /// What a click, Enter or Space does: open its job's log. It becomes a link, a tab stop.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    /// The menu of a right click: open the log, run it again, copy its link.
    #[must_use]
    pub fn context_menu(mut self, menu: impl Fn(&mut Window, &mut App) -> crate::Menu + 'static) -> Self {
        self.menu = Some(std::rc::Rc::new(menu));
        self
    }

    /// Its state in words ("failed"), added to its accessible name.
    #[must_use]
    pub fn state_label(mut self, label: impl Into<SharedString>) -> Self {
        self.state_label = Some(label.into());
        self
    }

    /// A detail at the end of its line: how long it ran, how long it has left, why it was
    /// skipped.
    #[must_use]
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Its job's steps, as a bar under it: one segment per step. The detail then says where it is
    /// ("step 4 of 9 · 2m 10s of ~3m 50s") or where it failed.
    #[must_use]
    pub fn steps(mut self, steps: impl IntoIterator<Item = Segment>) -> Self {
        self.steps = steps.into_iter().collect();
        self
    }

    /// Something at the end: a link to its log, a button to run it again.
    #[must_use]
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }
}

impl RenderOnce for CheckRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let height = cx.density().row_height(Row::OneLine);
        let theme = cx.theme();
        let (icon, color) = check_icon(self.state, cx);
        let (passed, failed, skipped, running) = (theme.success, theme.danger, theme.border, theme.primary);
        let hover = theme.list_hover;
        let small = Radius::Sm.get(cx);
        let bar = (!self.steps.is_empty()).then(|| {
            div()
                .flex()
                .gap(Space::Xxs)
                .pb(Space::Xs)
                .children(self.steps.iter().map(move |segment| {
                    let segment_bar = div().flex_1().h(Space::Xs).rounded(small);
                    match *segment {
                        Segment::Passed => segment_bar.bg(passed),
                        Segment::Failed => segment_bar.bg(failed),
                        Segment::Skipped | Segment::Waiting => segment_bar.bg(skipped),
                        Segment::Running(done) => segment_bar.bg(skipped).child(
                            div()
                                .h_full()
                                .w(gpui_kit::relative(done.clamp(0., 1.)))
                                .rounded(small)
                                .bg(running),
                        ),
                    }
                }))
        });
        let name = match &self.state_label {
            Some(state) => SharedString::from(format!("{}, {state}", self.name)),
            None => self.name.clone(),
        };
        let id = self.id.clone();
        let row = div()
            .h(height)
            .flex()
            .items_center()
            .gap(Space::Sm)
            .child(Icon::new(icon).text_color(color))
            .child(
                Label::new(self.name)
                    .id((self.id.clone(), "name"))
                    .typography(Typography::Sm)
                    .font_weight(FontWeight::MEDIUM)
                    .flex_1()
                    .truncate(),
            )
            .children(self.detail.map(|detail| {
                Label::new(detail)
                    .id((id.clone(), "detail"))
                    .flex_shrink_0()
                    .typography(Typography::Sm)
                    .muted(true)
            }))
            .children(self.trailing);
        let on_click = self.on_click;
        let stop = on_click
            .as_ref()
            .map(|_| crate::keyboard::tab_stop(&self.id, window, cx));
        let check = div()
            .id(self.id.clone())
            .test_support()
            .role(if on_click.is_some() { Role::Link } else { Role::ListItem })
            .aria_label(name.clone())
            .flex()
            .flex_col()
            .px(Space::Xs)
            .rounded(Radius::Md.get(cx))
            .child(row)
            .children(bar)
            .when_some(on_click.zip(stop), |check, (handler, (focus, ring))| {
                check
                    .cursor_pointer()
                    .hover(move |check| check.bg(hover))
                    .track_focus(&focus)
                    .on_click(move |event, window, cx| {
                        // A link: Space is left to scroll.
                        if crate::keyboard::clicks(Role::Link, event) {
                            handler(event, window, cx);
                        }
                    })
                    .when(ring, |check| {
                        gpui_kit::component::ThemeStyled::focus_ring_style(check, window, cx)
                    })
            })
            .refine_style(&style);
        match self.menu {
            Some(menu) => crate::ContextMenu::new((id, "menu"), name, check, move |window, cx| menu(window, cx))
                .into_any_element(),
            None => check.into_any_element(),
        }
    }
}

impl Styled for CheckRow {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// What someone wrote on an item: their avatar and name, when, their role, then the text.
///
/// Follows shadcn-svelte's [message](https://www.shadcn-svelte.com/docs/components/message),
/// in the quiet layout of a forge's conversation.
#[derive(IntoElement)]
pub struct Comment {
    style: StyleRefinement,
    id: ElementId,
    author: SharedString,
    avatar: Option<std::sync::Arc<std::path::Path>>,
    role: Option<SharedString>,
    time: Option<AnyElement>,
    body: Option<AnyElement>,
    footer: Option<AnyElement>,
    actions: Vec<AnyElement>,
    size: crate::tokens::ControlSize,
    folded: bool,
    on_fold: Option<(SharedString, SharedString, FoldHandler)>,
    excerpt: Option<SharedString>,
    highlight: Option<(crate::Highlight, SharedString)>,
}

/// What folding or unfolding a [`Comment`] does, given whether it is now folded.
type FoldHandler = std::rc::Rc<dyn Fn(&bool, &mut Window, &mut App)>;

impl Comment {
    /// A comment by `author`.
    pub fn new(id: impl Into<ElementId>, author: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            author: author.into(),
            avatar: None,
            role: None,
            time: None,
            body: None,
            footer: None,
            actions: Vec::new(),
            size: crate::tokens::ControlSize::Md,
            folded: false,
            on_fold: None,
            excerpt: None,
            highlight: None,
        }
    }

    /// Folded: one line with the avatar, the author, their role (Bot), the time and the body's
    /// first line ([`Comment::excerpt`]). Unfolded (unless set): as written. The owner keeps it,
    /// per item: a bot's comment starts folded.
    #[must_use]
    pub fn folded(mut self, folded: bool) -> Self {
        self.folded = folded;
        self
    }

    /// Makes it fold: its header (who, when) becomes one button that folds and unfolds it (a
    /// click, Enter or Space), named `show` while folded ("Show codecov\[bot\]'s comment") and
    /// `fold` while open ("Fold codecov\[bot\]'s comment"), translated. `handler` is given
    /// whether it is now folded.
    #[must_use]
    pub fn on_fold(
        mut self,
        show: impl Into<SharedString>,
        fold: impl Into<SharedString>,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_fold = Some((show.into(), fold.into(), std::rc::Rc::new(handler)));
        self
    }

    /// The body's first line, as plain text: what its folded line shows. From a Markdown body,
    /// [`Markdown::excerpt`](crate::Markdown::excerpt) gives it.
    #[must_use]
    pub fn excerpt(mut self, excerpt: impl Into<SharedString>) -> Self {
        self.excerpt = Some(excerpt.into());
        self
    }

    /// Shows it as the one pointed at (a link to it followed), folded or open: a quiet tint behind
    /// it, for a moment, reaching a little around it so that it moves nothing. `description` says
    /// it to assistive technology, translated ("The comment the link leads to"), after its
    /// author's name: for as long as its owner points at it, tint or not. Another
    /// [`Highlight`](crate::Highlight) plays the tint again.
    #[must_use]
    pub fn highlighted(mut self, highlight: &crate::Highlight, description: impl Into<SharedString>) -> Self {
        self.highlight = Some((highlight.clone(), description.into()));
        self
    }

    /// Its highlight and what says it, when it is the one pointed at: for what draws a line in its
    /// place, folded away.
    pub(crate) fn highlight(&self) -> Option<&(crate::Highlight, SharedString)> {
        self.highlight.as_ref()
    }

    /// Who wrote it.
    #[must_use]
    pub fn author(&self) -> &SharedString {
        &self.author
    }

    /// Adds an action at the end of its first line (reply, react, its menu), shown while the
    /// pointer is over it or the focus is in it; repeat for several.
    #[must_use]
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// The size of its avatar: [`ControlSize::Sm`](crate::tokens::ControlSize::Sm) in a narrow
    /// panel, `Md` unless set.
    #[must_use]
    pub fn size(mut self, size: crate::tokens::ControlSize) -> Self {
        self.size = size;
        self
    }

    /// The author's picture, a file on this computer: see [`Avatar::src`](crate::Avatar::src).
    #[must_use]
    pub fn avatar(mut self, file: impl Into<std::sync::Arc<std::path::Path>>) -> Self {
        self.avatar = Some(file.into());
        self
    }

    /// The author's role on the project: "Maintainer", "Bot".
    #[must_use]
    pub fn role(mut self, role: impl Into<SharedString>) -> Self {
        self.role = Some(role.into());
        self
    }

    /// When it was written: a [`RelativeTime`].
    #[must_use]
    pub fn time(mut self, time: impl IntoElement) -> Self {
        self.time = Some(time.into_any_element());
        self
    }

    /// What was written.
    #[must_use]
    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    /// What goes under the text: its reactions.
    #[must_use]
    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }
}

impl RenderOnce for Comment {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let small = self.size == crate::tokens::ControlSize::Sm;
        let folded = self.folded;
        let avatar = crate::Avatar::new((self.id.clone(), "avatar"), self.author.clone()).size(self.size);
        let avatar = match self.avatar.take() {
            Some(src) => avatar.src(src),
            None => avatar,
        };
        // Its actions show on hover, and while the focus is in it; none while folded.
        let actions = std::mem::take(&mut self.actions);
        let within = (!actions.is_empty() || self.on_fold.is_some()).then(|| {
            let within = window.use_keyed_state((self.id.clone(), "within"), cx, |_, cx| cx.focus_handle());
            within.read(cx).clone()
        });
        let focused = within
            .as_ref()
            .is_some_and(|within| within.contains_focused(window, cx));
        let group: SharedString = format!("comment-{}", self.id).into();
        let actions = (!folded && !actions.is_empty()).then(|| {
            // Tab reaches them, and the focus in the comment shows them.
            crate::keyboard::quiet_until_hovered(
                div()
                    .id((self.id.clone(), "actions"))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(Space::Xxs),
                group.clone(),
                focused,
            )
            .children(actions)
        });
        let (id, author) = (self.id.clone(), self.author.clone());
        let (body, footer) = (self.body.take(), self.footer.take());
        let (highlight, description) = self.highlight.take().unzip();
        let highlight = highlight.and_then(|highlight| highlight.under(&id, window, cx));
        let head = self.head(&group, focused, window, cx);
        (div()
            .id(id)
            .test_support()
            .role(Role::Comment)
            .aria_label(author)
            // gpui has no `aria-current` to set, and AccessKit gives it to Windows only: words say it
            // everywhere.
            .when_some(description, StatefulInteractiveElement::aria_description)
            .group(group)
            .when_some(within, |comment, within| comment.track_focus(&within))
            .flex()
            .gap(if small { Space::Sm } else { Space::Md })
            .children(highlight)
            // A small avatar sits on the first line of the name, not above it.
            .child(
                div()
                    .flex_shrink_0()
                    .when(small, |slot| slot.pt(Space::Xxs))
                    .child(avatar),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(Space::Xs)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Space::Sm)
                            .child(head)
                            .children(actions.map(|actions| actions.flex_shrink_0())),
                    )
                    .when(!folded, |column| column.children(body).children(footer)),
            ))
        .refine_style(&style)
    }
}

impl Comment {
    /// Its first line, the same folded and open: who, their role, when, and folded, the body's
    /// first line. With [`Comment::on_fold`], one button that folds and unfolds it (a WAI-ARIA
    /// disclosure), the same element in both states so the keyboard stays on it, its chevron
    /// quiet while open until the comment (its hover `group`) is hovered or `focused`.
    fn head(self, group: &SharedString, focused: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let small = self.size == crate::tokens::ControlSize::Sm;
        let (hover, muted) = (cx.theme().list_hover, cx.theme().muted_foreground);
        let folded = self.folded;
        let id: ElementId = (self.id.clone(), "toggle").into();
        let stop = self
            .on_fold
            .as_ref()
            .map(|_| crate::keyboard::tab_stop(&id, window, cx));
        // A tab stop, the head holds the keys: its Escape hides the cut name's tooltip.
        let escape = stop.as_ref().map(|_| {
            let escape = window
                .use_keyed_state((self.id.clone(), "escape"), cx, |_, _| Escape::default())
                .read(cx)
                .clone();
            escape.frame();
            escape
        });
        let keys = escape.clone();
        let ring = stop.as_ref().is_some_and(|(_, ring)| *ring);
        // Its name gives way to what follows it, kept whole (#883): a bot's long name is cut.
        let author = crate::display::CutText::new((self.id.clone(), "author"), self.author.clone());
        let author = match escape {
            Some(escape) => author.keyboard(ring, escape),
            None => author,
        };
        let author = author.label(
            |id| {
                Label::new(self.author.clone())
                    .id(id)
                    .when(small, |author| author.typography(Typography::Sm))
                    .font_weight(FontWeight::SEMIBOLD)
            },
            window,
            cx,
        );
        let head = div()
            .id(id)
            .test_support()
            .when_some(keys, |head, keys| {
                head.on_key_down(move |event, window, cx| keys.on_key(event, window, cx))
            })
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Space::Sm)
            .child(author)
            .children(self.role.map(|role| {
                crate::Tag::new((self.id.clone(), "role"), role)
                    .variant(crate::TagVariant::Outline)
                    .size(crate::tokens::ControlSize::Sm)
                    .flex_shrink_0()
            }))
            .children(self.time.map(|time| div().flex_shrink_0().child(time)))
            .when(folded, |head| {
                head.child(
                    Label::new(self.excerpt.unwrap_or_default())
                        .id((self.id.clone(), "excerpt"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .typography(Typography::Sm)
                        .muted(true),
                )
            });
        let Some(((show, fold, handler), (focus, ring))) = self.on_fold.zip(stop) else {
            return head.into_any_element();
        };
        let chevron = Icon::new(if folded {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        })
        .size(Space::Md)
        .text_color(muted);
        head.role(Role::Button)
            .aria_label(if folded { show } else { fold })
            .aria_expanded(!folded)
            .rounded(Radius::Md.get(cx))
            .cursor_pointer()
            .hover(move |head| head.bg(hover))
            .track_focus(&focus)
            // A click, and Enter or Space on the focused head (gpui's click).
            .on_click(move |_, window, cx| handler(&!folded, window, cx))
            .when(ring, |head| {
                gpui_kit::component::ThemeStyled::focus_ring_style(head, window, cx)
            })
            .when(!folded, |head| head.child(div().flex_1()))
            .child(crate::keyboard::quiet_until_hovered(
                div()
                    .id((self.id.clone(), "chevron"))
                    .test_support()
                    .flex_shrink_0()
                    .child(chevron),
                group.clone(),
                folded || focused,
            ))
            .into_any_element()
    }
}

impl Styled for Comment {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// Something that happened to an item, on one line: an icon, who, what, when.
#[derive(IntoElement)]
pub struct TimelineEvent {
    style: StyleRefinement,
    id: ElementId,
    icon: IconName,
    actor: SharedString,
    action: SharedString,
    time: Option<AnyElement>,
    size: crate::tokens::ControlSize,
}

impl TimelineEvent {
    /// `actor` did `action` ("pushed 2 commits"); `icon` says what kind of event it is.
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        actor: impl Into<SharedString>,
        action: impl Into<SharedString>,
    ) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            icon,
            actor: actor.into(),
            action: action.into(),
            time: None,
            size: crate::tokens::ControlSize::Md,
        }
    }

    /// Its size: [`ControlSize::Sm`](crate::tokens::ControlSize::Sm) lines its icon up with a
    /// small [`Comment`]'s avatar; `Md` unless set.
    #[must_use]
    pub fn size(mut self, size: crate::tokens::ControlSize) -> Self {
        self.size = size;
        self
    }

    /// When: a [`RelativeTime`].
    #[must_use]
    pub fn time(mut self, time: impl IntoElement) -> Self {
        self.time = Some(time.into_any_element());
        self
    }
}

impl RenderOnce for TimelineEvent {
    fn render(mut self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let theme = cx.theme();
        let (muted, secondary) = (theme.muted_foreground, theme.secondary);
        let small = self.size == crate::tokens::ControlSize::Sm;
        let name: SharedString = format!("{} {}", self.actor, self.action).into();
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::ListItem)
            .aria_label(name)
            .flex()
            .items_center()
            .gap(Space::Sm)
            .child(
                div()
                    .size(if small { Space::Lg } else { Space::Xl })
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(!small, |icon| icon.bg(secondary))
                    .child(Icon::new(self.icon).text_color(muted)),
            )
            .child(
                Label::new(self.actor)
                    .id((self.id.clone(), "actor"))
                    .typography(Typography::Sm)
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                Label::new(self.action)
                    .id((self.id, "action"))
                    .typography(Typography::Sm)
                    .muted(true),
            )
            .children(self.time))
        .refine_style(&style)
    }
}

impl Styled for TimelineEvent {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl std::fmt::Debug for CheckRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckRow")
            .field("id", &self.id)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Comment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Comment")
            .field("id", &self.id)
            .field("author", &self.author)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for TimelineEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimelineEvent")
            .field("id", &self.id)
            .field("actor", &self.actor)
            .finish_non_exhaustive()
    }
}
