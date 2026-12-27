//! The images of a [`Markdown`](super::Markdown): drawn through a loader its owner gives, never
//! fetched by the kit.
//!
//! A paragraph of images alone (an attachment, a screenshot on its own line) draws them as a
//! block, each as wide as it is, or as its size hints say, and never wider than the column; an
//! image among words is at most a line tall, as an emoji. Each keeps its aspect ratio. While it
//! loads its alt text shows, muted; when it can't be had, or waits to be asked for, an icon and
//! why show too, so it never looks like a link its author wrote. It is a link: a click, or
//! Enter, tells the loader to open it.
//!
//! An image is laid out by its size alone ([`ImageLoad::Ready`]). Its pixels are asked for only
//! when it is on screen or a screen away, for the size it is drawn at ([`ImageLoader::pixels`]):
//! a page of large screenshots holds no more pixels than it shows.

use std::sync::Arc;

use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::{
    GlobalState, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    TestTextExt as _,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, ThemeStyled as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, DevicePixels, Edges, ElementId, ImageSource, MouseButton, Pixels, RenderImage, Role,
    SharedString, SharedUri, Size, TestSupportExt as _, Window, canvas, div, img, relative, size,
};

use super::{Places, escape, opens};
use crate::display::icon::{Icon, IconSize, IconTone};
use crate::tokens::{Radius, Space, Typography, TypographyExt as _, Width, content_pixels};
use crate::{IconName, keyboard};

/// What an image is now, as its loader has it. The words are the owner's, shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageLoad {
    /// Not here yet: its alt text shows meanwhile, or these words without one.
    Loading(SharedString),
    /// Here, so large in pixels: enough to lay it out. Its pixels are asked for apart
    /// ([`ImageLoader::pixels`]).
    Ready(Size<DevicePixels>),
    /// Not read until the user asks for it (activates it): an icon, its alt text and these
    /// words, which say so.
    Waiting(SharedString),
    /// It can't be had (not found, refused, too large, not an image): a warning, its alt text
    /// and these words, which say why.
    Failed(SharedString),
}

/// Where the images a text names may be, for them to draw: any other shows as its alt text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImagesFrom {
    /// On the web (`http`, `https`): what any text may name.
    #[default]
    Web,
    /// On the web, or in a file of this machine (`file:///…`, never another host's): only for a
    /// text whose author may show the user's files.
    WebAndFiles,
}

impl ImagesFrom {
    /// Whether the image at `url` may draw.
    pub(super) fn has(self, url: &str) -> bool {
        opens(url) || (self == Self::WebAndFiles && is_file(url))
    }
}

/// Whether `url` is a file's on this machine. A path's spaces may be written as they are.
fn is_file(url: &str) -> bool {
    const SCHEME: &str = "file:///";
    url.get(..SCHEME.len())
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case(SCHEME))
        && url.len() > SCHEME.len()
        && !url.chars().any(char::is_control)
}

/// Where the images of a [`Markdown`](super::Markdown) come from: its owner, who fetches them
/// off the UI thread (with whatever a host needs, a token, a cache, a size cap), never the kit.
///
/// Only addresses where it draws from ([`from`](ImageLoader::from)) reach it; any other image
/// shows as its alt text.
pub trait ImageLoader: Send + Sync + 'static {
    /// Where the images it draws may be: on the web alone, unless it says otherwise. Always the
    /// same.
    fn from(&self) -> ImagesFrom {
        ImagesFrom::Web
    }

    /// The image at `url` now. Called while drawing: it never waits. While it is
    /// [`Loading`](ImageLoad::Loading), the loader draws the window again once it is here or
    /// failed, as gpui's assets do (`window.use_asset` notifies the view that asked).
    fn image(&self, url: &SharedUri, window: &mut Window, cx: &mut App) -> ImageLoad;

    /// The pixels of the image at `url`, which is [`Ready`](ImageLoad::Ready), to draw at `size`
    /// on the screen. Called while drawing, only for an image on screen or a screen away: it
    /// never waits. `None` until some are here: the loader draws the view again once they are.
    /// Fewer pixels than `size` may be given meanwhile; those not asked for lately may be let go.
    fn pixels(
        &self,
        url: &SharedUri,
        size: Size<DevicePixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>>;

    /// Opens the image at `url`, clicked or Entered: larger, or in the browser, as the owner
    /// decides. `place` is its place among the text's images
    /// ([`Markdown::images_in`](super::Markdown::images_in)): which one it is, of those at the same
    /// address.
    fn open(&self, url: &SharedUri, place: usize, window: &mut Window, cx: &mut App);
}

/// How an image among words draws, as its loader has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Among {
    /// Here: the image.
    Image,
    /// Loading: its alt link, or a link saying these words without an alt text.
    Words(SharedString),
    /// It can't be had, or waits to be asked for: an icon named by these words (why), then its
    /// alt link, or a link saying them without an alt text.
    Noted(SharedString),
}

/// How the image at `url` draws among words, as `loader` has it now.
pub(super) fn among(loader: &dyn ImageLoader, url: &str, window: &mut Window, cx: &mut App) -> Among {
    match loader.image(&SharedUri::from(url.to_owned()), window, cx) {
        ImageLoad::Loading(words) => Among::Words(words),
        ImageLoad::Ready(_) => Among::Image,
        ImageLoad::Waiting(words) | ImageLoad::Failed(words) => Among::Noted(words),
    }
}

/// The largest size hint taken, in CSS pixels: the largest side a GPU commonly draws, beyond any
/// screen; a larger one is no hint, so no size reaches the layout near `f32::MAX`.
const MAX_HINT: f32 = 16_384.;

/// A size an image's author asked for: in CSS pixels, or a share of the column.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Hint {
    /// So many pixels.
    Pixels(f32),
    /// So many percent of the column, up to 100.
    Percent(f32),
}

impl Hint {
    /// The hint `value` writes (`300`, `300px`, `50%`), or `None` for anything else.
    pub(super) fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if let Some(percent) = value.strip_suffix('%') {
            let percent: f32 = percent.trim().parse().ok()?;
            return (percent > 0. && percent <= 100.).then_some(Self::Percent(percent));
        }
        let pixels: f32 = value.strip_suffix("px").unwrap_or(value).trim().parse().ok()?;
        (pixels > 0. && pixels <= MAX_HINT).then_some(Self::Pixels(pixels))
    }

    fn write(self) -> String {
        match self {
            Self::Pixels(pixels) => format!("{pixels}"),
            Self::Percent(percent) => format!("{percent}%"),
        }
    }
}

/// The size an image's author asked for, each side or not.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Hints {
    pub(super) width: Option<Hint>,
    pub(super) height: Option<Hint>,
}

impl Hints {
    /// The title a Markdown image carries its hints in (` "=300x200"`, with its space), or
    /// nothing without any: Markdown has no syntax of its own for an image's size.
    pub(super) fn title(self) -> String {
        if self.width.is_none() && self.height.is_none() {
            return String::new();
        }
        let side = |hint: Option<Hint>| hint.map_or_else(String::new, Hint::write);
        format!(" \"={}x{}\"", side(self.width), side(self.height))
    }

    /// The hints a Markdown image's `title` carries (`=300x200`, `=x40`, `=50%x`); none in any
    /// other title.
    pub(super) fn from_title(title: Option<&str>) -> Self {
        let Some((width, height)) = title.and_then(|title| title.strip_prefix('=')?.split_once('x')) else {
            return Self::default();
        };
        Self {
            width: Hint::parse(width),
            height: Hint::parse(height),
        }
    }
}

/// How wide a block image draws, before the column caps it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum BlockWidth {
    /// So many CSS pixels.
    Pixels(f32),
    /// A share of the column, from 0 to 1.
    Share(f32),
}

/// How wide a block image of `natural` size (CSS pixels) draws, its `hints` honoured: both in
/// pixels, it fits in the box they make, its aspect kept; one, that side; neither, its own.
pub(super) fn block_width(natural: (f32, f32), hints: Hints) -> BlockWidth {
    let (width, height) = natural;
    match (hints.width, hints.height) {
        (Some(Hint::Pixels(wide)), Some(Hint::Pixels(tall))) => {
            BlockWidth::Pixels(width * (wide / width).min(tall / height))
        }
        (Some(Hint::Pixels(wide)), _) => BlockWidth::Pixels(wide),
        (Some(Hint::Percent(percent)), _) => BlockWidth::Share(percent / 100.),
        (None, Some(Hint::Pixels(tall))) => BlockWidth::Pixels(tall * width / height),
        (None, _) => BlockWidth::Pixels(width),
    }
}

/// The size an image of `natural` size draws among words, in CSS pixels: as its `hints` say (a
/// share of the column counts as none: a line has no column), then no taller than `line`.
pub(super) fn inline_size(natural: (f32, f32), hints: Hints, line: f32) -> (f32, f32) {
    let ratio = natural.0 / natural.1;
    let width = match block_width(natural, hints) {
        BlockWidth::Pixels(width) => width,
        BlockWidth::Share(_) => natural.0,
    };
    let height = (width / ratio).min(line);
    (height * ratio, height)
}

/// An image of the text: where it is, its words, the size its author asked for.
#[derive(Debug, Clone)]
pub(super) struct Picture {
    url: SharedUri,
    /// Its alt text, or its address without one: its name once it shows.
    words: SharedString,
    /// Its alt text, if its author gave one.
    alt: Option<SharedString>,
    hints: Hints,
    /// Where it starts in the marked text: its key in [`Places`].
    start: usize,
}

impl Picture {
    /// The image `node` shows, if it may be asked for: only where images draw `from`.
    fn of(node: &Node, from: ImagesFrom, cx: &MarkdownParseContext<'_>) -> Option<Self> {
        let Node::Image(image) = node else { return None };
        if !from.has(&image.url) {
            return None;
        }
        Some(Self {
            url: SharedUri::from(image.url.clone()),
            words: image_words(node)?.into(),
            alt: (!image.alt.trim().is_empty()).then(|| image.alt.clone().into()),
            hints: Hints::from_title(image.title.as_deref()),
            start: cx.offset() + image.position.as_ref()?.start.offset,
        })
    }
}

/// The words of an image node: its alt text, or its address without one.
pub(super) fn image_words(node: &Node) -> Option<String> {
    let (alt, url) = match node {
        Node::Image(image) => (image.alt.clone(), Some(image.url.clone())),
        Node::ImageReference(image) => (image.alt.clone(), None),
        _ => return None,
    };
    Some(if alt.trim().is_empty() {
        url.unwrap_or_default()
    } else {
        alt
    })
}

/// The name of the nodes [`Images`] makes.
const INLINE: &str = "image";

/// Draws the images among words: through the loader when there is one and the image is where it
/// draws from; as their words otherwise, never fetched.
pub(super) struct Images {
    /// The id of the piece of text it draws in: its images' ids start with it.
    pub(super) id: SharedString,
    pub(super) loader: Option<Arc<dyn ImageLoader>>,
    pub(super) places: Places,
}

impl MarkdownPlugin for Images {
    fn name(&self) -> &str {
        INLINE
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let words = image_words(node)?;
        let picture = self
            .loader
            .as_ref()
            .and_then(|loader| Picture::of(node, loader.from(), cx));
        Some(
            MarkdownNode::new(INLINE, picture)
                .text(words.clone())
                .markdown(escape(&words)),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        // Without a loader, or not where it draws from: drawn as its words. An image among words reaches
        // the view once it has come (until then it is its alt link, which wraps), or as the
        // icon before its alt link when it can't be had; one that went since is its words
        // until the text is marked again.
        let picture = node.data::<Option<Picture>>()?.clone()?;
        let loader = self.loader.clone()?;
        let load = loader.image(&picture.url, window, cx);
        let id = ElementId::Name(format!("{}/image@{:?}", self.id, node.source_range()).into());
        match &load {
            ImageLoad::Loading(_) => return None,
            ImageLoad::Ready(_) => {}
            ImageLoad::Waiting(why) => return Some(InlineElement::new(noted(id, false, why, context))),
            ImageLoad::Failed(why) => return Some(InlineElement::new(noted(id, true, why, context))),
        }
        // The image fills the line's height.
        Some(InlineElement::new(Shown {
            id,
            place: self.places.at(picture.start)?,
            picture,
            load,
            loader,
            inline: Some(context.line_height()),
        }))
    }
}

/// The icon before the alt link of an image among words that `failed`, or waits to be asked for:
/// `why` is its name.
fn noted(id: ElementId, failed: bool, why: &SharedString, context: &InlineRenderContext) -> impl IntoElement {
    let tip = why.clone();
    div()
        .id((id.clone(), "why"))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .h(context.line_height())
        .pr(Space::Xs)
        .flex()
        .items_center()
        .child(note_icon(failed).label(id, why.clone()))
}

/// The icon of an image that `failed`, or waits to be asked for.
fn note_icon(failed: bool) -> Icon {
    if failed {
        Icon::new(IconName::CircleAlert)
            .size(IconSize::Sm)
            .tone(IconTone::Warning)
    } else {
        Icon::new(IconName::Download).size(IconSize::Sm).tone(IconTone::Muted)
    }
}

/// The name of the nodes [`BlockImages`] makes.
const BLOCK: &str = "images";

/// Draws a paragraph of images alone (spaces and line breaks between them) as a block: each
/// fits the column.
pub(super) struct BlockImages {
    /// The id of the piece of text it draws in: its images' ids start with it.
    pub(super) id: SharedString,
    pub(super) loader: Arc<dyn ImageLoader>,
    pub(super) places: Places,
}

impl MarkdownPlugin for BlockImages {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        BLOCK
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Paragraph(paragraph) = node else { return None };
        let mut pictures = Vec::new();
        for child in &paragraph.children {
            match child {
                Node::Image(_) => pictures.push(Picture::of(child, self.loader.from(), cx)?),
                Node::Text(text) if text.value.trim().is_empty() => {}
                Node::Break(_) => {}
                _ => return None,
            }
        }
        if pictures.is_empty() {
            return None;
        }
        let words = pictures
            .iter()
            .map(|picture| picture.words.as_ref())
            .collect::<Vec<_>>()
            .join(" ");
        Some(
            MarkdownNode::new(BLOCK, pictures)
                .text(words)
                .markdown(cx.node_source(node).unwrap_or_default().to_owned()),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let start = node.source_range().map_or(0, |range| range.start);
        let pictures = node.data::<Vec<Picture>>().cloned().unwrap_or_default();
        let shown: Vec<Shown> = pictures
            .into_iter()
            .enumerate()
            .filter_map(|(index, picture)| Some((index, self.places.at(picture.start)?, picture)))
            .map(|(index, place, picture)| Shown {
                place,
                id: ElementId::Name(format!("{}/image@{start}-{index}", self.id).into()),
                load: self.loader.image(&picture.url, window, cx),
                picture,
                loader: self.loader.clone(),
                inline: None,
            })
            .collect();
        div().flex().flex_wrap().gap(Space::Sm).children(shown)
    }
}

/// One image, as its loader has it: the image, or its words, muted, while it loads or when it
/// can't be had. A link to it in every state.
#[derive(IntoElement)]
struct Shown {
    id: ElementId,
    picture: Picture,
    /// Its place among the text's images.
    place: usize,
    /// What its loader has of it, asked once a frame.
    load: ImageLoad,
    loader: Arc<dyn ImageLoader>,
    /// Among words: the line's height. A block otherwise.
    inline: Option<Pixels>,
}

impl RenderOnce for Shown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            picture,
            place,
            load,
            loader,
            inline,
        } = self;
        let (focus, ring) = keyboard::tab_stop(&id, window, cx);
        let url = picture.url.clone();
        let opener = loader.clone();
        // A link to the image, as a forge draws an attachment: a click or Enter opens it, Space
        // is left to scroll.
        let link = div()
            .id(id.clone())
            .test_support()
            .role(Role::Link)
            .aria_label(name(&picture, &load))
            .cursor_pointer()
            // A press on it is the image's, no start of a selection: that would give the text the
            // focus, taking it from what the click opens.
            .on_mouse_down(MouseButton::Left, |_, _, cx| GlobalState::suppress_text_selection(cx))
            .on_click(move |event, window, cx| {
                if keyboard::clicks(Role::Link, event) {
                    opener.open(&url, place, window, cx);
                }
            })
            .track_focus(&focus)
            .when(ring, |link| link.focus_ring_style(window, cx));
        let natural = match load {
            ImageLoad::Ready(size) => (side(size.width), side(size.height)),
            ImageLoad::Loading(words) => return stand_in(link, &picture, None, &words, window, cx),
            ImageLoad::Waiting(why) => return stand_in(link, &picture, Some(false), &why, window, cx),
            ImageLoad::Failed(why) => return stand_in(link, &picture, Some(true), &why, window, cx),
        };
        if natural.0 <= 0. || natural.1 <= 0. {
            return link.into_any_element();
        }
        let ratio = natural.0 / natural.1;
        let url = picture.url.clone();
        // Named once, by the link around it, as a browser names a link from its image.
        let image = pixels((id, "image"), move |size, window, cx| {
            loader.pixels(&url, size, window, cx)
        });
        if let Some(line_height) = inline {
            // The line's height in CSS pixels, as the image's size is.
            let tall = f32::from(line_height) / f32::from(content_pixels(1.).to_pixels(window.rem_size()));
            let (width, height) = inline_size(natural, picture.hints, tall);
            return link
                .w(content_pixels(width))
                .h(content_pixels(height))
                .child(image)
                .into_any_element();
        }
        let link = match block_width(natural, picture.hints) {
            BlockWidth::Pixels(width) => link.w(content_pixels(width)),
            BlockWidth::Share(share) => link.w(relative(share)),
        };
        link.flex_none()
            .max_w(relative(1.))
            .aspect_ratio(ratio)
            .child(image)
            .into_any_element()
    }
}

/// What a screen reader says of `picture`: its alt text, and why it does not show when it can't
/// be had or waits.
fn name(picture: &Picture, load: &ImageLoad) -> SharedString {
    match (load, &picture.alt) {
        (ImageLoad::Ready(_), _) | (ImageLoad::Loading(_), Some(_)) => picture.words.clone(),
        (ImageLoad::Waiting(why) | ImageLoad::Failed(why), Some(alt)) => format!("{alt} · {why}").into(),
        (ImageLoad::Loading(words) | ImageLoad::Waiting(words) | ImageLoad::Failed(words), None) => words.clone(),
    }
}

/// An image filling its parent: its pixels asked of `load` for the size it has there
/// ([`ImageLoader::pixels`]), once it is on screen or a screen away. Muted until they come. Its
/// parent names it.
pub(crate) fn pixels(
    id: impl Into<ElementId>,
    load: impl FnOnce(Size<DevicePixels>, &mut Window, &mut App) -> Option<Arc<RenderImage>> + 'static,
) -> impl IntoElement {
    let id = id.into();
    canvas(
        move |bounds, window, cx| {
            let shown = near(bounds, window.content_mask().bounds)
                .then(|| load(on_screen(bounds, window.scale_factor()), window, cx))?;
            let mut element = match shown {
                Some(image) => img(ImageSource::Render(image)).id(id).size_full().into_any_element(),
                None => div().size_full().bg(cx.theme().muted).into_any_element(),
            };
            element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            Some(element)
        },
        |_, element, window, cx| {
            if let Some(mut element) = element {
                element.paint(window, cx);
            }
        },
    )
    .size_full()
}

/// Whether `bounds` is in `view` (what its scroll area shows), or as near as another of it: an
/// image scrolled to is there already.
fn near(bounds: Bounds<Pixels>, view: Bounds<Pixels>) -> bool {
    let around = Edges {
        top: view.size.height,
        right: view.size.width,
        bottom: view.size.height,
        left: view.size.width,
    };
    view.extend(around).intersects(&bounds)
}

/// The pixels of a screen of `scale` that `bounds` covers, a part of one counted whole.
fn on_screen(bounds: Bounds<Pixels>, scale: f32) -> Size<DevicePixels> {
    #[expect(clippy::cast_possible_truncation, reason = "a size on a screen, far below i32::MAX")]
    let covered = |side: Pixels| DevicePixels::from((f32::from(side) * scale).ceil() as i32);
    size(covered(bounds.size.width), covered(bounds.size.height))
}

/// A side of an image, in CSS pixels: one image pixel each, as a browser draws it unzoomed.
#[expect(
    clippy::cast_precision_loss,
    reason = "an image's side is far below the 2^24 pixels an f32 holds exactly"
)]
pub(crate) fn side(pixels: DevicePixels) -> f32 {
    i32::from(pixels) as f32
}

/// What stands for an image while it loads (`noted` is `None`), when it can't be had
/// (`Some(true)`) or while it waits to be asked for (`Some(false)`): its alt text, muted, wrapping
/// in the column, and, noted, an icon before it and `words`, which say why, after it. Without an
/// alt text, `words` alone: never its address. A block whose author gave a reasonable box
/// ([`reserved`]) keeps that room, so the text after it barely moves when it comes (the image
/// fits its own aspect in that box).
fn stand_in<E: ParentElement + Styled + IntoElement>(
    link: E,
    picture: &Picture,
    noted: Option<bool>,
    words: &SharedString,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let line_height = window.line_height();
    let text = |words: &SharedString| div().child(words.clone()).test_text(words.clone());
    let said = div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(text(picture.alt.as_ref().unwrap_or(words)))
        .when(noted.is_some() && picture.alt.is_some(), |said| {
            said.child(text(words).typography(Typography::Xs))
        });
    let link = link
        .text_color(theme.muted_foreground)
        .flex_none()
        .max_w(relative(1.))
        .flex()
        .gap(Space::Sm)
        .when_some(noted, |link, failed| {
            // On the first line, whatever the lines after it.
            let first_line = div().flex_none().flex().items_center().h(line_height);
            link.child(first_line.child(note_icon(failed)))
        })
        .child(said);
    let link = match reserved(picture.hints) {
        Some((width, height)) => link
            .w(content_pixels(width))
            .aspect_ratio(width / height)
            // No taller than a reading column is wide, however narrow the column.
            .max_h(Width::Reading)
            .overflow_hidden(),
        None if noted.is_none() => return link.into_any_element(),
        None => link,
    };
    link.p(Space::Sm)
        .rounded(Radius::Md.get(cx))
        .bg(theme.muted)
        .into_any_element()
}

/// How much longer than wide, or wider than tall, the box an author gave may be for its room to
/// be kept: a panorama or a phone's screenshot is within it; past it (a 1 × 99 999 bar) the box
/// is no picture, and only the words show.
const MAX_ASPECT: f32 = 8.;

/// The room a block keeps while its image loads or when it can't be had: the box its author gave
/// in pixels, both sides, its aspect within [`MAX_ASPECT`]; none otherwise.
fn reserved(hints: Hints) -> Option<(f32, f32)> {
    let Hints {
        width: Some(Hint::Pixels(width)),
        height: Some(Hint::Pixels(height)),
    } = hints
    else {
        return None;
    };
    let aspect = width / height;
    (aspect.is_finite() && (1. / MAX_ASPECT..=MAX_ASPECT).contains(&aspect)).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "a window's and an image's sizes, not a design's"
    )]
    fn pixels_are_asked_a_screen_away_at_most_and_for_the_size_on_the_screen() {
        use gpui_kit::{point, px};
        let at = |top: f32| Bounds {
            origin: point(px(0.), px(top)),
            size: size(px(100.), px(50.)),
        };
        let view = Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(400.), px(300.)),
        };
        assert!(near(at(100.), view), "on screen");
        assert!(near(at(590.), view) && near(at(-340.), view), "a screen away");
        assert!(!near(at(610.), view) && !near(at(-360.), view), "further");
        assert_eq!(
            on_screen(at(0.), 1.255),
            size(DevicePixels::from(126), DevicePixels::from(63))
        );
    }

    #[test]
    fn hints_read_back_from_their_title() {
        for (hints, title) in [
            (Hints::default(), ""),
            (
                Hints {
                    width: Some(Hint::Pixels(300.)),
                    height: None,
                },
                " \"=300x\"",
            ),
            (
                Hints {
                    width: Some(Hint::Percent(50.)),
                    height: Some(Hint::Pixels(12.5)),
                },
                " \"=50%x12.5\"",
            ),
        ] {
            assert_eq!(hints.title(), title);
            let read = Hints::from_title(title.trim().strip_prefix('"').and_then(|t| t.strip_suffix('"')));
            assert_eq!(read, hints, "{title}");
        }
        assert_eq!(Hints::from_title(Some("A screenshot")), Hints::default());
        assert_eq!(Hints::from_title(Some("=wide x tall")), Hints::default());
    }

    #[test]
    fn a_block_image_is_its_own_size_or_its_hints() {
        let shot = (192., 128.);
        let pixels = |width| Some(Hint::Pixels(width));
        assert_eq!(block_width(shot, Hints::default()), BlockWidth::Pixels(192.));
        assert_eq!(
            block_width(
                shot,
                Hints {
                    width: pixels(96.),
                    height: None
                }
            ),
            BlockWidth::Pixels(96.)
        );
        assert_eq!(
            block_width(
                shot,
                Hints {
                    width: None,
                    height: pixels(32.)
                }
            ),
            BlockWidth::Pixels(48.),
            "its aspect kept"
        );
        assert_eq!(
            block_width(
                shot,
                Hints {
                    width: pixels(96.),
                    height: pixels(96.)
                }
            ),
            BlockWidth::Pixels(96.),
            "it fits in both"
        );
        assert_eq!(
            block_width(
                shot,
                Hints {
                    width: pixels(960.),
                    height: pixels(32.)
                }
            ),
            BlockWidth::Pixels(48.),
            "it fits in both, the other way"
        );
        assert_eq!(
            block_width(
                shot,
                Hints {
                    width: Some(Hint::Percent(50.)),
                    height: pixels(10.)
                }
            ),
            BlockWidth::Share(0.5)
        );
    }

    #[test]
    fn only_a_reasonable_box_keeps_room() {
        let pixels = |width, height| Hints {
            width: Some(Hint::Pixels(width)),
            height: Some(Hint::Pixels(height)),
        };
        assert_eq!(reserved(pixels(1263., 544.)), Some((1263., 544.)));
        assert_eq!(reserved(pixels(1., 99_999.)), None, "a bar: past the largest hint");
        assert_eq!(reserved(pixels(10., 9_000.)), None, "a bar");
        assert_eq!(reserved(pixels(9_000., 10.)), None, "a line");
        assert_eq!(
            reserved(Hints {
                width: Some(Hint::Pixels(300.)),
                height: None
            }),
            None
        );
        assert_eq!(Hint::parse("3e38"), None, "past the largest hint");
        assert_eq!(Hint::parse("16384"), Some(Hint::Pixels(16_384.)));
    }

    #[test]
    fn an_image_among_words_is_at_most_a_line_tall() {
        assert_eq!(inline_size((192., 128.), Hints::default(), 20.), (30., 20.));
        assert_eq!(
            inline_size((80., 20.), Hints::default(), 20.),
            (80., 20.),
            "a badge as tall as the line"
        );
        assert_eq!(
            inline_size(
                (64., 64.),
                Hints {
                    width: Some(Hint::Pixels(16.)),
                    height: None
                },
                20.
            ),
            (16., 16.),
            "smaller as asked"
        );
    }
}
