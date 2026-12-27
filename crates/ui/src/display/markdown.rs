use std::hash::{BuildHasher as _, RandomState};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use gargouille_model::{Container, ItemKey};
use gpui_kit::StyleRefinement;
use gpui_kit::base::markdown_ast::Node;
use gpui_kit::base::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
};
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Role, SharedString, SharedUri, TestSupportExt as _, Window, div};

mod html;
mod image;

pub use image::{ImageLoad, ImageLoader, ImagesFrom};
pub(crate) use image::{pixels, side};

use crate::ItemChip;
use crate::live;
use crate::tokens::{Space, Typography};

/// Text written in Markdown: a description, a comment, what an agent says. The items it names
/// (`#12`, `acme/widget!7`, `KEY-3`, a link to a pull request) show as they are now, as
/// [`ItemChip`]s; code, links the author named, and items the
/// [directory](crate::live::ItemDirectory) does not know, stay as written.
///
/// Every Markdown of the app is one, so a reference reads the same in a conversation and in a
/// description.
///
/// The text is untrusted: anyone can write a forge's description or comment, and an agent
/// repeats what it reads. So nothing in it reaches out or runs:
/// - a link opens only if it is `http` or `https`; any other (`javascript:`, `file:`, `data:`,
///   an app's own scheme) shows as its text, not clickable;
/// - an image is never fetched by it: with a loader from its owner ([`Markdown::images`]), an
///   image on the web (`![alt](url)`, an `<img src>`) draws through it, its alt text muted while it
///   loads or when it fails; without one, its alt text shows, as a link to it when it is `http(s)`;
/// - `<details>` and its `<summary>` fold their Markdown as a forge does;
/// - a safe subset of HTML (lists, paragraphs and line breaks, headings, quotes, code, emphasis,
///   links and images on the web, tables) draws as the Markdown it means, Dependabot's release
///   notes and commits among them; any other HTML (scripts, styles, event attributes) shows as
///   the text it is written as;
/// - headings are no bigger than a section title, so `# !!!` doesn't shout over the page.
#[derive(Debug, IntoElement)]
pub struct Markdown {
    style: StyleRefinement,
    id: ElementId,
    text: SharedString,
    home: Option<Container>,
    images: Option<Images>,
    /// Its first image's place among those of the whole text: a fold's body starts where the text
    /// before it left off.
    first: usize,
    /// How many `<details>` it is folded in: past [`MAX_DETAILS`], they stay text.
    depth: u8,
}

/// An image a [`Markdown`] draws, or would once it has come: where its loader draws from
/// ([`ImagesFrom`]), and not in a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextImage {
    /// Where it is.
    pub url: SharedUri,
    /// Its alt text, if its author gave one.
    pub alt: Option<SharedString>,
}

/// How deep `<details>` fold in one another before the deeper ones show as text: an untrusted
/// text nesting hundreds would cost a parse per level and a deep stack.
const MAX_DETAILS: u8 = 4;

impl Markdown {
    /// `text`, in Markdown.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            style: StyleRefinement::default(),
            id: id.into(),
            text: text.into(),
            home: None,
            images: None,
            first: 0,
            depth: 0,
        }
    }

    /// The first line `source` says, as plain text: the first paragraph or heading with words,
    /// its first line, without its Markdown (a link's text without its URL, code without its
    /// backticks), HTML (comments, tags, pictures) and code blocks skipped. What a folded
    /// [`Comment`](crate::Comment) shows of a bot's body.
    #[must_use]
    pub fn excerpt(source: &str) -> SharedString {
        let options = markdown::ParseOptions::gfm();
        let Ok(Ok(root)) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| markdown::to_mdast(source, &options)))
        else {
            return first_line(source);
        };
        first_line(&first_words(&root).unwrap_or_default())
    }

    /// The images `source` shows, in reading order, those of its folds (`<details>`) among them:
    /// read as it is drawn, so an image's place here is the one
    /// [`ImageLoader::open`] says. The same image twice is there twice. `from` is what the
    /// loader it is drawn with says ([`ImageLoader::from`]).
    #[must_use]
    pub fn images_in(source: &str, from: ImagesFrom) -> Vec<TextImage> {
        images_in(source, from, 0)
    }

    /// Where bare references are read, a repository or that of the item the text is about (its
    /// key says it): `#12` in a comment of `acme/widget` is `acme/widget#12`. Without one they
    /// stay text.
    #[must_use]
    pub fn home(mut self, home: impl Into<Container>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Draws its images through `loader`, which fetches them and opens one clicked: a paragraph
    /// of images alone (or an image alone on its line) as a block, each as wide as it is or as
    /// its `width` and `height` say, never wider than the column, its alt text muted until it
    /// comes; one among words at most a line tall, its alt link until it comes; each keeps its
    /// aspect, and is named by its alt text. One that can't be had, or waits to be asked for,
    /// shows an icon and the loader's words saying why. Its pixels are asked for near the screen
    /// only, for the size it draws at. Without a loader, an image is its alt text.
    #[must_use]
    pub fn images(mut self, loader: Arc<dyn ImageLoader>) -> Self {
        self.images = Some(Images(loader));
        self
    }

    /// Its pieces, ready to draw: cut and marked again only when something they depend on changed.
    fn pieces(
        &self,
        home: Option<&Container>,
        images: Option<&dyn ImageLoader>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Piece> {
        // Cut and marked once per text, home, resolver revision and whether images draw: not on
        // every frame.
        let key = (
            self.text.clone(),
            home.cloned(),
            live::references_revision(cx),
            images.map(ImageLoader::from),
            self.first,
        );
        let cache = window.use_keyed_state((self.id.clone(), "marked"), cx, |_, _| None::<Marked>);
        // Marked again when an image among words came or failed since, or an item was learned or
        // forgotten: it draws otherwise.
        let asked = cache
            .read(cx)
            .as_ref()
            .filter(|marked| marked.key == key)
            .map(|marked| marked.asked.clone());
        let unchanged = asked.is_some_and(|asked| {
            asked.items.iter().all(|(key, known)| live::knows(key, cx) == *known)
                && images.is_none_or(|loader| {
                    asked
                        .images
                        .iter()
                        .all(|(url, among)| image::among(loader, url, window, cx) == *among)
                })
        });
        let cached = cache
            .read(cx)
            .as_ref()
            .filter(|_| unchanged)
            .map(|marked| marked.pieces.clone());
        cached.unwrap_or_else(|| {
            let (pieces, asked) = cut_and_mark(&self.text, (self.depth, self.first), home, images, window, cx);
            cache.update(cx, |cache, _| {
                *cache = Some(Marked {
                    key,
                    pieces: pieces.clone(),
                    asked: Rc::new(asked),
                });
            });
            pieces
        })
    }
}

/// The loader a [`Markdown`] draws its images through.
#[derive(Clone)]
struct Images(Arc<dyn ImageLoader>);

impl std::fmt::Debug for Images {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Images")
    }
}

impl RenderOnce for Markdown {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let style = std::mem::take(&mut self.style);

        let home = self.home.take();
        let images = self.images.take().map(|images| images.0);
        let pieces = self.pieces(home.as_ref(), images.as_deref(), window, cx);
        let id = self.id.clone();
        let text = |at: ElementId, marked: SharedString, places: Places| {
            // Its images' ids start with the piece's: two pieces' images never share a focus.
            let piece: SharedString = at.to_string().into();
            let view = TextView::markdown(at, marked)
                // Raw HTML shows as its text. Before the plugin: the extensions hold the plugins.
                .markdown_extensions(MarkdownExtensions::default().raw_html(false))
                .plugin(ItemReferences(id.to_string().into()));
            // A paragraph of images alone is a block of them; an image among words is inline;
            // without a loader, any image reaching the view (none should) is its words.
            let view = match &images {
                Some(loader) => view.plugin(image::BlockImages {
                    id: piece.clone(),
                    loader: loader.clone(),
                    places: places.clone(),
                }),
                None => view,
            };
            view.plugin(image::Images {
                id: piece,
                loader: images.clone(),
                places,
            })
            // Headings no bigger than a section title: `# !!!` doesn't shout over the page.
            .style(TextViewStyle::default().heading_font_size(heading_size))
            // Anything not on the web shows as its text, with no link colour, and opens nothing.
            .link(|link, _| opens(&link.url).then(|| link.clone()))
        };
        let single = pieces.len() == 1;
        let children = pieces.into_iter().enumerate().map(|(index, piece)| match piece {
            // One piece keeps the id it always had.
            Piece::Text(marked, places) if single => {
                text((self.id.clone(), "text").into(), marked, places).into_any_element()
            }
            Piece::Text(marked, places) => text(
                ElementId::NamedInteger(format!("{}-text", self.id).into(), index as u64),
                marked,
                places,
            )
            .into_any_element(),
            // A `<details>`: a disclosure, closed unless written `open`; its body is Markdown
            // under the same rules (and may fold more).
            Piece::Details {
                summary,
                open,
                body,
                first,
            } => {
                let at = ElementId::NamedInteger(format!("{}-details", self.id).into(), index as u64);
                let mut body = Markdown::new((at.clone(), "body"), body);
                body.depth = self.depth + 1;
                body.first = first;
                let body = match &home {
                    Some(home) => body.home(home.clone()),
                    None => body,
                };
                let body = match &images {
                    Some(loader) => body.images(loader.clone()),
                    None => body,
                };
                crate::Collapsible::new(at, summary)
                    .open(open)
                    .content(body)
                    .into_any_element()
            }
        });
        (div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Document)
            .when(!single, |text| text.flex().flex_col().gap(Space::Sm))
            .children(children))
        .refine_style(&style)
    }
}

/// The parts of `text`, `depth` folds around it already: past [`MAX_DETAILS`], one.
fn parts_of(text: &str, depth: u8) -> Vec<Part> {
    if depth < MAX_DETAILS {
        split_details(text)
    } else {
        vec![Part::Text(text.to_owned())]
    }
}

/// [`Markdown::images_in`], for a text `depth` folds deep.
fn images_in(text: &str, from: ImagesFrom, depth: u8) -> Vec<TextImage> {
    parts_of(text, depth)
        .into_iter()
        .flat_map(|part| match part {
            Part::Text(text) => {
                let source = html::to_markdown(&text);
                rewrites(&source, from, |_| Vec::new())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(_, rewrite)| match rewrite {
                        Rewrite::Image(image) if image.shows => Some(TextImage {
                            url: image.url.into(),
                            alt: (!image.alt.trim().is_empty()).then(|| image.alt.into()),
                        }),
                        _ => None,
                    })
                    .collect()
            }
            Part::Details { body, .. } => images_in(&body, from, depth + 1),
        })
        .collect()
}

/// `text` cut around its folds (`depth` of them around it already) and marked: its pieces, its
/// images counted from `first`, and what was asked about.
fn cut_and_mark(
    text: &str,
    (depth, mut first): (u8, usize),
    home: Option<&Container>,
    images: Option<&dyn ImageLoader>,
    window: &mut Window,
    cx: &mut App,
) -> (Vec<Piece>, Asked) {
    let from = images.map_or_else(ImagesFrom::default, ImageLoader::from);
    let mut asked = Asked::default();
    let pieces = parts_of(text, depth)
        .into_iter()
        .map(|part| match part {
            Part::Text(text) => {
                let source = html::to_markdown(&text);
                let mut found = rewrites(&source, from, |text| live::find_references(text, home, cx));
                // An item nobody knows stays what the author wrote: words, or a link that opens.
                if let Some(found) = &mut found {
                    found.retain(|(_, rewrite)| {
                        let Rewrite::Item(key) = rewrite else { return true };
                        let known = live::knows(key, cx);
                        asked.items.push((key.clone(), known));
                        known
                    });
                }
                let (marked, places) = match images {
                    Some(loader) => {
                        // How each image among words draws, asked once and kept.
                        let mut among = |url: &str| {
                            let among = image::among(loader, url, window, cx);
                            asked.images.push((url.to_owned(), among.clone()));
                            among
                        };
                        mark(&source, found, Some(&mut among), &mut first)
                    }
                    None => mark(&source, found, None, &mut first),
                };
                Piece::Text(marked, places)
            }
            Part::Details { summary, open, body } => {
                let start = first;
                first += images_in(&body, from, depth + 1).len();
                Piece::Details {
                    summary: summary.into(),
                    open,
                    body: body.into(),
                    first: start,
                }
            }
        })
        .collect();
    (pieces, asked)
}

impl Styled for Markdown {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// A part of a text: Markdown, or a `<details>` block with its summary and body.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// Markdown, drawn as such.
    Text(String),
    /// `<details><summary>summary</summary>body</details>`: a disclosure, its body Markdown.
    Details { summary: String, open: bool, body: String },
}

/// A `<details>` block opened and not closed yet.
struct Opened {
    /// Where its opening tag starts.
    start: usize,
    /// Where its body starts: after the HTML block holding the tag.
    body: usize,
    /// What followed the summary in that block.
    prefix: String,
    summary: String,
    open: bool,
    /// How many `<details>` are open, this one included.
    depth: usize,
}

/// Where in `html` the `</details>` closing the outer one of `depth` open ones starts, or how
/// many stay open after it.
fn closing(html: &str, mut depth: usize) -> Result<usize, usize> {
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(found) = lower[at..].find("details") {
        let name = at + found;
        at = name + "details".len();
        if lower[..name].ends_with("</") {
            depth -= 1;
            if depth == 0 {
                return Ok(name - 2);
            }
        } else if lower[..name].ends_with('<') && lower[at..].starts_with(['>', ' ', '\t', '\n', '\r']) {
            depth += 1;
        }
    }
    Err(depth)
}

/// The first line with words of `text`, trimmed.
fn first_line(text: &str) -> SharedString {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
        .into()
}

/// The words of the first paragraph or heading under `node` that has some.
fn first_words(node: &Node) -> Option<String> {
    match node {
        Node::Paragraph(_) | Node::Heading(_) => {
            let mut words = String::new();
            inline_words(node, &mut words);
            (!words.trim().is_empty()).then_some(words)
        }
        // What is not prose: no words of a line.
        Node::Html(_) | Node::Code(_) | Node::Table(_) | Node::Math(_) | Node::Definition(_) => None,
        _ => node.children()?.iter().find_map(first_words),
    }
}

/// The words of the inline `node`, added to `words`: text, code and a link's text; no HTML or
/// picture.
fn inline_words(node: &Node, words: &mut String) {
    match node {
        Node::Text(text) => words.push_str(&text.value),
        Node::InlineCode(code) => words.push_str(&code.value),
        Node::Break(_) => words.push('\n'),
        Node::Html(_) | Node::Image(_) | Node::ImageReference(_) | Node::FootnoteReference(_) => {}
        _ => {
            for child in node.children().map_or(&[][..], Vec::as_slice) {
                inline_words(child, words);
            }
        }
    }
}

/// `source` cut around its top-level `<details>` blocks, the only HTML drawn as what it means
/// (a forge's issue templates fold logs in them); any other HTML stays text.
fn split_details(source: &str) -> Vec<Part> {
    let options = markdown::ParseOptions::gfm();
    let Ok(Ok(root)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| markdown::to_mdast(source, &options)))
    else {
        return vec![Part::Text(source.to_owned())];
    };
    let children = root.children().map_or(&[][..], Vec::as_slice);
    let mut parts = Vec::new();
    let mut end = 0;
    let mut opened: Option<Opened> = None;
    // Text between folds that draws nothing (whitespace, a `<br>`) is no part, and no gap.
    let push_text = |parts: &mut Vec<Part>, text: &str| {
        if !html::draws_nothing(text) {
            parts.push(Part::Text(text.to_owned()));
        }
    };
    for child in children {
        let Node::Html(_) = child else { continue };
        let Some((start, stop)) = child
            .position()
            .map(|position| (position.start.offset, position.end.offset))
            .filter(|(start, stop)| source.get(*start..*stop).is_some())
        else {
            continue;
        };
        // One HTML block may hold several folds, one after another (Dependabot writes its
        // release notes and its commits without a blank line between them): read it to its end.
        let mut at = start;
        while at < stop {
            let block = &source[at..stop];
            match opened.take() {
                None => {
                    // The block's first fold starts it; a later one may follow other HTML.
                    let found = if at == start {
                        opening(block).map(|opening| (0, opening))
                    } else {
                        next_opening(block)
                    };
                    let Some((offset, (open, summary, rest))) = found else {
                        break;
                    };
                    let tag = at + offset;
                    match closing(rest, 1) {
                        Ok(close) => {
                            push_text(&mut parts, &source[end..tag]);
                            parts.push(Part::Details {
                                summary,
                                open,
                                body: rest[..close].trim_start().to_owned(),
                            });
                            end = stop - (rest.len() - close - "</details>".len());
                            at = end;
                        }
                        Err(depth) => {
                            opened = Some(Opened {
                                start: tag,
                                body: stop,
                                prefix: rest.trim_start().to_owned(),
                                summary,
                                open,
                                depth,
                            });
                            break;
                        }
                    }
                }
                Some(mut details) => match closing(block, details.depth) {
                    Ok(close) => {
                        push_text(&mut parts, &source[end..details.start]);
                        let body = format!("{}{}{}", details.prefix, &source[details.body..at], &block[..close]);
                        parts.push(Part::Details {
                            summary: details.summary,
                            open: details.open,
                            body: body.trim_start().to_owned(),
                        });
                        end = at + close + "</details>".len();
                        at = end;
                    }
                    Err(depth) => {
                        details.depth = depth;
                        opened = Some(details);
                        break;
                    }
                },
            }
        }
    }
    // Never closed: its body runs to the end, as a browser shows it.
    if let Some(details) = opened {
        push_text(&mut parts, &source[end..details.start]);
        let body = format!("{}{}", details.prefix, &source[details.body..]);
        parts.push(Part::Details {
            summary: details.summary,
            open: details.open,
            body: body.trim_start().to_owned(),
        });
        end = source.len();
    }
    push_text(&mut parts, &source[end..]);
    if parts.is_empty() {
        parts.push(Part::Text(String::new()));
    }
    parts
}

/// An HTML block opening `<details>`: whether it is `open`, its summary (as plain text, or
/// "Details"), and what follows the summary.
fn opening(block: &str) -> Option<(bool, String, &str)> {
    let trimmed = block.trim_start();
    let lower = trimmed.get(..8)?.to_ascii_lowercase();
    if lower != "<details" {
        return None;
    }
    let after_name = &trimmed[8..];
    if !after_name.starts_with(['>', ' ', '\t', '\n', '\r']) {
        return None;
    }
    let tag_end = after_name.find('>')?;
    let open = after_name[..tag_end]
        .split_ascii_whitespace()
        .any(|attribute| attribute.eq_ignore_ascii_case("open") || attribute.to_ascii_lowercase().starts_with("open="));
    let rest = after_name[tag_end + 1..].trim_start();
    if rest.get(..8).is_some_and(|name| name.eq_ignore_ascii_case("<summary"))
        && let (Some(start), Some(stop)) = (rest.find('>'), find_ascii(rest, "</summary>"))
        && start < stop
    {
        let summary = strip_tags(&rest[start + 1..stop]);
        let summary = if summary.trim().is_empty() {
            "Details".to_owned()
        } else {
            summary.trim().to_owned()
        };
        return Some((open, summary, &rest[stop + "</summary>".len()..]));
    }
    Some((open, "Details".to_owned(), rest))
}

/// The first `<details>` opening in `html`, past its start: where, and what [`opening`] reads.
fn next_opening(html: &str) -> Option<(usize, (bool, String, &str))> {
    let mut from = 0;
    while let Some(found) = find_ascii(&html[from..], "<details") {
        let at = from + found;
        if let Some(opening) = opening(&html[at..]) {
            return Some((at, opening));
        }
        from = at + 1;
    }
    None
}

/// Where `needle` (ASCII) is in `haystack`, in any case.
fn find_ascii(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

/// `html`'s text, its tags dropped.
fn strip_tags(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for character in html.chars() {
        match character {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(character),
            _ => {}
        }
    }
    text
}

/// A text cut by [`split_details`] and marked by [`mark`], and what it was made from.
struct Marked {
    key: (SharedString, Option<Container>, u64, Option<ImagesFrom>, usize),
    pieces: Vec<Piece>,
    asked: Rc<Asked>,
}

/// What marking a text asked about, and what it was told: another answer marks it again.
#[derive(Default)]
struct Asked {
    /// The items it names, and whether the directory knew each.
    items: Vec<(ItemKey, bool)>,
    /// The images among its words, and how each drew.
    images: Vec<(String, image::Among)>,
}

/// A part of a [`Markdown`], ready to draw.
#[derive(Clone)]
enum Piece {
    /// Marked Markdown, and where its images are in it.
    Text(SharedString, Places),
    /// A `<details>` block.
    Details {
        summary: SharedString,
        open: bool,
        body: SharedString,
        /// Its first image's place in the whole text.
        first: usize,
    },
}

/// The images written in a marked text: where each starts in it, and its place among the images
/// of the whole text ([`Markdown::images_in`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Places(Arc<[(usize, usize)]>);

impl Places {
    /// The place of the image starting at `start`; `None` for none the author wrote (the icon
    /// before one that can't be had).
    fn at(&self, start: usize) -> Option<usize> {
        self.0
            .iter()
            .find_map(|(written, place)| (*written == start).then_some(*place))
    }
}

/// The scheme of the links [`mark`] makes. A text is anyone's: with a scheme known beforehand its
/// author could write such a link, titled with what a copy of its chip would hold unseen. So it is
/// drawn at random, once per run, and never shown nor copied.
static SCHEME: LazyLock<String> = LazyLock::new(|| {
    // The standard library's hashers have random keys, from the system.
    let drawn = RandomState::new().hash_one("gargouille-item");
    format!("gargouille-item-{drawn:016x}:")
});

/// What [`mark`] puts in place of a part of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Rewrite {
    /// A reference: a link to the item, drawn as its chip.
    Item(ItemKey),
    /// An image, never fetched by the kit: its alt text, a link to it if it may open and
    /// `linked`; or, with a loader, the image.
    Image(Image),
}

/// An image of the text, as [`collect`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Image {
    alt: String,
    /// Where it is: a reference's resolved, empty for one not defined.
    url: String,
    /// Not in a link: it may become one.
    linked: bool,
    /// Whether it draws as an image once it has come, given a loader: where that one draws from
    /// ([`ImagesFrom`]), and not in a link, which stays the author's.
    shows: bool,
    /// How it is written for the view: a reference written inline, `None` as the source has it.
    written: Option<String>,
    /// The paragraph it is in, if any.
    paragraph: Option<Range<usize>>,
}

/// What [`mark`] rewrites in `source`, in order, none in another; `None` when the text can't be
/// read. Its images draw `from` there.
fn rewrites(
    source: &str,
    from: ImagesFrom,
    find: impl Fn(&str) -> Vec<(Range<usize>, ItemKey)>,
) -> Option<Vec<(Range<usize>, Rewrite)>> {
    // Read as the view reads it (no raw HTML): what this skips, the view must not draw either.
    let options = view_options();
    // markdown 1.0.0 panics on some inputs (wooorm/markdown-rs#275): such a text shows as text.
    let Ok(Ok(root)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| markdown::to_mdast(source, &options)))
    else {
        return None;
    };
    let mut definitions = std::collections::HashMap::new();
    collect_definitions(&root, &mut definitions);
    let mut found = Vec::new();
    collect(&root, source, &find, (&definitions, from), (true, None), &mut found);
    found.sort_by_key(|(range, _)| range.start);
    let mut end = 0;
    found.retain(|(range, _)| {
        let apart = range.start >= end;
        if apart {
            end = range.end;
        }
        apart
    });
    Some(found)
}

/// `source` with what was `found` in it ([`rewrites`]) rewritten: every item its text names made a
/// link to [`SCHEME`] and the item's key, titled with what was written there ([`named`] reads
/// both back), and every image made its alt text, unless `images` draw (it says how the image at
/// a URL draws among words): then an image that shows, not in a link, stays (a reference written
/// inline); one alone on a line of a paragraph becomes a paragraph of its own, a block; one among
/// words stays once it has come, its alt text until then, so it wraps as words do, after an image
/// named by why (its icon) when it can't be had. Code, raw HTML and links the author wrote keep
/// their text; a bare link to an item (an autolink) becomes the item.
/// `next` is the place of its first image in the whole text, moved past its last; where those
/// written are is said too.
fn mark(
    source: &str,
    found: Option<Vec<(Range<usize>, Rewrite)>>,
    mut images: Option<&mut dyn FnMut(&str) -> image::Among>,
    next: &mut usize,
) -> (SharedString, Places) {
    let Some(found) = found else {
        return (escape(source).into(), Places::default());
    };
    if found.is_empty() {
        return (SharedString::new(source), Places::default());
    }
    let mut places = Vec::new();
    let mut marked = String::with_capacity(source.len() + found.len() * 64);
    let mut end = 0;
    for (range, rewrite) in found {
        marked.push_str(&source[end..range.start]);
        match rewrite {
            Rewrite::Item(key) => {
                let written = escape(&source[range.clone()]);
                unbang(&mut marked);
                marked.push('[');
                marked.push_str(&written);
                marked.push_str("](<");
                marked.push_str(&SCHEME);
                marked.push_str(&key.to_string());
                marked.push_str("> \"");
                marked.push_str(&written);
                marked.push_str("\")");
            }
            Rewrite::Image(image) => {
                let place = image.shows.then(|| {
                    let place = *next;
                    *next += 1;
                    place
                });
                if let Some(place) = place
                    && let Some(among) = images.as_deref_mut()
                {
                    let written = image.written.as_deref().unwrap_or(&source[range.clone()]);
                    if let Some((start, goes_on)) = block_image(source, &range, end, &image, written, &mut marked) {
                        places.push((start, place));
                        end = goes_on;
                        continue;
                    }
                    match among(&image.url) {
                        image::Among::Image => {
                            unbang(&mut marked);
                            places.push((marked.len(), place));
                            marked.push_str(written);
                        }
                        image::Among::Words(words) => alt_text(&image, &words, &mut marked),
                        image::Among::Noted(why) => {
                            if fits_brackets(&image.url) {
                                unbang(&mut marked);
                                marked.push_str("![");
                                marked.push_str(&escape(&why));
                                marked.push_str("](<");
                                marked.push_str(&image.url);
                                marked.push_str(">)");
                            }
                            alt_text(&image, &why, &mut marked);
                        }
                    }
                    end = range.end;
                    continue;
                }
                alt_text(&image, &image.url, &mut marked);
            }
        }
        end = range.end;
    }
    marked.push_str(&source[end..]);
    (marked.into(), Places(places.into()))
}

/// Writes `image` as its alt text (`instead` without one) after `marked`: a link to it when it may open and is not in a
/// link already.
fn alt_text(image: &Image, instead: &str, marked: &mut String) {
    let text = if image.alt.trim().is_empty() {
        instead
    } else {
        image.alt.as_str()
    };
    if image.linked && opens(&image.url) && fits_brackets(&image.url) {
        unbang(marked);
        marked.push('[');
        marked.push_str(&escape(text));
        marked.push_str("](<");
        marked.push_str(&image.url);
        marked.push_str(">)");
    } else {
        marked.push_str(&escape(text));
    }
}

/// Whether `url` can be written in angle brackets: anything but those, a backslash and line
/// ends.
fn fits_brackets(url: &str) -> bool {
    !url.contains(['<', '>', '\\', '\n', '\r'])
}

/// Writes `image` (at `range` of `source`, `written` for the view) as a block after `marked`
/// (which holds `source` to its start, from `end`), if it is alone on its line of its paragraph:
/// a blank line around it, written with the markers of the line that opened the paragraph (`> `,
/// an item's indent), so it stays in the quote or the item even on a lazy line. Where it starts in
/// `marked`, and where the source goes on from; `None` when it is not alone, `marked` untouched.
fn block_image(
    source: &str,
    range: &Range<usize>,
    end: usize,
    image: &Image,
    written: &str,
    marked: &mut String,
) -> Option<(usize, usize)> {
    let paragraph = image.paragraph.clone()?;
    let line_start = |at: usize| source[..at].rfind('\n').map_or(0, |found| found + 1);
    let markers = |text: &str| text.chars().all(|character| matches!(character, '>' | ' ' | '\t'));
    let start = line_start(range.start);
    let line_end = source[range.end..].find('\n').map_or(source.len(), |at| range.end + at);
    // Words before it on its line, or after it (a backslash breaking the line aside): inline.
    let first = range.start == paragraph.start;
    if !(first || (start > paragraph.start && start >= end && markers(&source[start..range.start])))
        || !matches!(source[range.end..line_end].trim(), "" | "\\")
    {
        return None;
    }
    // The paragraph's own markers, a list item's marker as its indent.
    let container: String = source[line_start(paragraph.start)..paragraph.start]
        .chars()
        .map(|character| {
            if matches!(character, '>' | '\t') {
                character
            } else {
                ' '
            }
        })
        .collect();
    let blank = container.trim_end();
    if !first {
        marked.truncate(marked.len() - (range.start - start));
        marked.push_str(blank);
        marked.push('\n');
        marked.push_str(&container);
    }
    let written_at = marked.len();
    marked.push_str(written);
    if line_end >= paragraph.end {
        return Some((written_at, range.end));
    }
    // The next line goes on in the container, its own markers (none on a lazy line) replaced.
    let next = line_end + 1;
    let own = source[next..]
        .find(|character: char| !matches!(character, '>' | ' ' | '\t'))
        .unwrap_or(source.len() - next);
    marked.push('\n');
    marked.push_str(blank);
    marked.push('\n');
    marked.push_str(&container);
    Some((written_at, next + own))
}

/// The URLs the link and image definitions of `node` give, by identifier.
fn collect_definitions(node: &Node, definitions: &mut std::collections::HashMap<String, String>) {
    if let Node::Definition(definition) = node {
        definitions
            .entry(definition.identifier.clone())
            .or_insert_with(|| definition.url.clone());
    }
    for child in node.children().into_iter().flatten() {
        collect_definitions(child, definitions);
    }
}

/// `text` with every ASCII punctuation escaped: Markdown reads it as the text it is.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for character in text.chars() {
        if character.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// The references and images in `node`, as byte ranges of `source`; `at`: whether an image
/// there may become a link (not inside one), and the paragraph it is in; `known`: what reference
/// images are defined as, and where images draw from.
fn collect(
    node: &Node,
    source: &str,
    find: &impl Fn(&str) -> Vec<(Range<usize>, ItemKey)>,
    known: (&std::collections::HashMap<String, String>, ImagesFrom),
    at: (bool, Option<&Range<usize>>),
    found: &mut Vec<(Range<usize>, Rewrite)>,
) {
    let (linkable, paragraph) = at;
    let (definitions, from) = known;
    let span = node
        .position()
        .map(|position| position.start.offset..position.end.offset)
        .filter(|span| source.get(span.clone()).is_some());
    let image = |alt: &str, url: &str, written: Option<String>| {
        Rewrite::Image(Image {
            alt: alt.to_owned(),
            url: url.to_owned(),
            linked: linkable,
            shows: linkable && from.has(url),
            written,
            paragraph: paragraph.cloned(),
        })
    };
    match node {
        Node::Text(_) if linkable => {
            let Some(span) = span else { return };
            found.extend(
                find(&source[span.clone()])
                    .into_iter()
                    // An escaped marker (`\#12`) is not a reference.
                    .filter(|(range, _)| !escaped(source, span.start + range.start))
                    .map(|(range, key)| (span.start + range.start..span.start + range.end, Rewrite::Item(key))),
            );
        }
        Node::Paragraph(_) => {
            for child in node.children().into_iter().flatten() {
                collect(child, source, find, known, (linkable, span.as_ref()), found);
            }
        }
        Node::Link(link) => {
            // An autolink, `<https://…>` or a bare URL, is the item it points to; a link the
            // author named keeps their words (an image in them shows as its alt text).
            let Some(span) = span else { return };
            let written = source.get(span.clone()).unwrap_or_default();
            if written.trim_start_matches('<').trim_end_matches('>') == link.url
                && let [(range, key)] = find(&link.url).as_slice()
                && *range == (0..link.url.len())
            {
                found.push((span, Rewrite::Item(key.clone())));
                return;
            }
            for child in &link.children {
                collect(child, source, find, known, (false, paragraph), found);
            }
        }
        Node::LinkReference(link) => {
            for child in &link.children {
                collect(child, source, find, known, (false, paragraph), found);
            }
        }
        Node::Image(picture) => {
            if let Some(span) = span {
                found.push((span, image(&picture.alt, &picture.url, None)));
            }
        }
        Node::ImageReference(picture) => {
            if let Some(span) = span {
                // Resolved by its definition, written inline for the view; else its alt text.
                let url = definitions
                    .get(&picture.identifier)
                    .filter(|url| from.has(url) && fits_brackets(url));
                let rewrite = match url {
                    Some(url) => image(&picture.alt, url, Some(format!("![{}](<{url}>)", escape(&picture.alt)))),
                    None => Rewrite::Image(Image {
                        alt: picture.alt.clone(),
                        url: String::new(),
                        linked: false,
                        shows: false,
                        written: None,
                        paragraph: None,
                    }),
                };
                found.push((span, rewrite));
            }
        }
        Node::Code(_)
        | Node::InlineCode(_)
        | Node::Html(_)
        | Node::Definition(_)
        | Node::InlineMath(_)
        | Node::Math(_)
        | Node::Text(_) => {}
        _ => {
            for child in node.children().into_iter().flatten() {
                collect(child, source, find, known, at, found);
            }
        }
    }
}

/// Whether a link to `url` may open: only on the web (`http`, `https`), whatever its case.
fn opens(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) else {
        return false;
    };
    // A host, and nothing a browser would read differently from what shows.
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty()
        && !url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

/// How the view parses a text: GFM without raw HTML.
fn view_options() -> markdown::ParseOptions {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.html_flow = false;
    options.constructs.html_text = false;
    options
}

/// Escapes a `!` ending `marked`, so that the link written after it isn't read as an image.
fn unbang(marked: &mut String) {
    if marked.ends_with('!') && !escaped(marked, marked.len() - 1) {
        marked.pop();
        marked.push_str("\\!");
    }
}

/// A heading's size: the first two levels a panel title's, the others the body's.
fn heading_size(level: u8, body: gpui_kit::Pixels) -> gpui_kit::Pixels {
    if level <= 2 {
        body * (Typography::Lg.size().0 / Typography::Md.size().0)
    } else {
        body
    }
}

/// An item a text names, as [`mark`] wrote it in the link it made.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Named {
    key: ItemKey,
    /// What the author wrote, to the byte: a reference, a link, a link in angle brackets.
    written: SharedString,
}

impl Named {
    /// What it reads as: what was written, a link out of its angle brackets.
    fn text(&self) -> SharedString {
        self.written
            .strip_prefix('<')
            .and_then(|link| link.strip_suffix('>'))
            .map_or_else(|| self.written.clone(), SharedString::new)
    }
}

/// The item the link to `url`, titled `title`, names, if [`mark`] made it. Read from the title,
/// which nothing parses once escaped: the link's own text goes through Markdown again, where an
/// address is another link.
fn named(url: &str, title: Option<&str>) -> Option<Named> {
    Some(Named {
        key: url.strip_prefix(SCHEME.as_str())?.parse().ok()?,
        written: SharedString::new(title?),
    })
}

/// Whether the character at `at` is escaped: an odd run of backslashes before it (`\\#12` is a
/// backslash, then `#12`).
fn escaped(source: &str, at: usize) -> bool {
    let run = source[..at].bytes().rev().take_while(|&byte| byte == b'\\').count();
    run % 2 == 1
}

/// Draws the links [`mark`] made as [`ItemChip`]s.
/// Its chips' ids start with the [`Markdown`]'s own, so two texts naming one item do not share
/// a chip's state.
struct ItemReferences(SharedString);

/// The name of the nodes [`ItemReferences`] makes.
const NODE: &str = "item";

impl MarkdownPlugin for ItemReferences {
    fn name(&self) -> &str {
        NODE
    }

    fn parse(&self, node: &Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Link(link) = node else { return None };
        let named = named(&link.url, link.title.as_deref())?;
        let (text, written) = (named.text(), named.written.clone());
        Some(MarkdownNode::new(NODE, named).text(text).markdown(written))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let key = node.data::<Named>()?.key.clone();
        let id = SharedString::from(format!("{}/{key}@{:?}", self.0, node.source_range()));
        let (font_size, line_height) = (context.font_size(), context.line_height());
        // The chip is a line tall with its text centred, as TextView sets a line: its baseline is
        // the line's.
        let space = window
            .text_system()
            .shape_line(" ".into(), font_size, &[context.text_style().to_run(1)], None);
        let baseline = (line_height - space.ascent - space.descent) / 2. + space.ascent;
        Some(
            InlineElement::new(ItemChip::new(id, key, node.as_text().to_owned()).line(font_size, line_height))
                .with_baseline(baseline),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`mark`], for a text on its own, without where its images are, and with a [`SCHEME`] the
    /// tests can name.
    fn mark_references(
        source: &str,
        find: impl Fn(&str) -> Vec<(Range<usize>, ItemKey)>,
        images: Option<&mut dyn FnMut(&str) -> image::Among>,
    ) -> SharedString {
        let marked = mark(source, rewrites(source, ImagesFrom::Web, find), images, &mut 0).0;
        marked.replace(SCHEME.as_str(), "gargouille-item:").into()
    }

    /// The addresses and alt texts of the images `source` shows.
    fn listed(source: &str) -> Vec<(String, Option<String>)> {
        listed_from(source, ImagesFrom::Web)
    }

    /// The same, drawing `from` there.
    fn listed_from(source: &str, from: ImagesFrom) -> Vec<(String, Option<String>)> {
        Markdown::images_in(source, from)
            .into_iter()
            .map(|image| (image.url.to_string(), image.alt.map(String::from)))
            .collect()
    }

    #[test]
    fn the_images_of_a_text_are_listed_as_they_are_read() {
        let one = |url: &str, alt: Option<&str>| (format!("https://e.com/{url}"), alt.map(str::to_owned));
        assert_eq!(
            listed(
                "![First](https://e.com/a.png) and <img alt=\"Second\" src=\"https://e.com/b.png\"> in words\n\n\
                 <details><summary>More</summary>\n\n![](https://e.com/c.png)\n\n\
                 <details>\n\n![Deep][deep]\n\n[deep]: https://e.com/d.png\n\n</details>\n\n</details>\n\n\
                 | a | b |\n|---|---|\n| ![First](https://e.com/a.png) | x |"
            ),
            [
                one("a.png", Some("First")),
                one("b.png", Some("Second")),
                one("c.png", None),
                one("d.png", Some("Deep")),
                one("a.png", Some("First")),
            ],
            "the same one twice is there twice"
        );
    }

    #[test]
    fn what_draws_no_image_is_not_listed() {
        for text in [
            "`![x](https://e.com/a.png)`",
            "```\n![x](https://e.com/a.png)\n```",
            "![x](data:image/png;base64,AAAA) ![x](file:///a.png) ![x](/uploads/a.png)",
            "[![x](https://e.com/a.png)](https://e.com)",
            "![x][nowhere]",
        ] {
            assert_eq!(listed(text), [], "{text}");
        }
    }

    #[test]
    fn a_files_image_shows_only_where_files_may() {
        let text = "![Shot](file:///w/a.png) and ![Ref][r]\n\n[r]: FILE:///w/b%20c.png\n\n\
                    <details>\n\n![Deep](<file:///w/my shot.png>)\n\n</details>";
        assert_eq!(listed(text), []);
        let urls: Vec<_> = listed_from(text, ImagesFrom::WebAndFiles)
            .into_iter()
            .map(|(url, _)| url)
            .collect();
        assert_eq!(
            urls,
            ["file:///w/a.png", "FILE:///w/b%20c.png", "file:///w/my shot.png"]
        );
        for other in [
            "![x](file://host/share/a.png)",
            "![x](file:///)",
            "![x](/w/a.png)",
            "![x](a.png)",
            "![x](data:image/png;base64,AAAA)",
            "[![x](file:///w/a.png)](https://e.com)",
        ] {
            assert_eq!(listed_from(other, ImagesFrom::WebAndFiles), [], "{other}");
        }
    }

    #[test]
    fn a_files_image_that_cant_be_had_is_no_link() {
        let source = "Before ![shot](file:///w/a.png) after";
        let found = rewrites(source, ImagesFrom::WebAndFiles, |_| Vec::new());
        let mut failed = |_: &str| image::Among::Noted("Gone".into());
        assert_eq!(
            mark(source, found, Some(&mut failed), &mut 0).0.as_ref(),
            "Before ![Gone](<file:///w/a.png>)shot after"
        );
    }

    #[test]
    fn an_images_place_is_said_where_it_is_written() {
        let source = "x ![a](https://e.com/a.png) y\n\n![b](https://e.com/b.png)\n![a](https://e.com/a.png)";
        let mut next = 3;
        let (marked, places) = mark(
            source,
            rewrites(source, ImagesFrom::Web, |_| Vec::new()),
            Some(&mut |_| image::Among::Image),
            &mut next,
        );
        assert_eq!(next, 6);
        let written: Vec<_> = places
            .0
            .iter()
            .map(|(start, place)| (&marked[*start..*start + 4], *place))
            .collect();
        assert_eq!(written, [("![a]", 3), ("![b]", 4), ("![a]", 5)], "{marked}");
    }

    #[test]
    fn an_excerpt_is_the_first_line_of_words_without_markdown_or_html() {
        // Real bodies of bots' comments (podman-desktop#20504).
        assert_eq!(
            Markdown::excerpt(include_str!("../stories/data/podman-desktop-20504-coderabbit.md")),
            "No actionable comments were generated in the recent review."
        );
        assert_eq!(
            Markdown::excerpt(include_str!("../stories/data/podman-desktop-20504-codecov.md")),
            "Codecov Report"
        );
        assert_eq!(
            Markdown::excerpt("```\nlog\n```\n\nSee [the guide](https://example.org) and `cargo test`.\nMore."),
            "See the guide and cargo test."
        );
        assert_eq!(Markdown::excerpt("<!-- only a comment -->"), "");
    }

    fn key(text: &str) -> ItemKey {
        text.parse().unwrap()
    }

    /// Finds `#12` and the URL of change 7, as a source would.
    fn find(text: &str) -> Vec<(Range<usize>, ItemKey)> {
        let mut found = Vec::new();
        if let Some(start) = text.find("#12") {
            found.push((start..start + 3, key("github:github.com/acme/widget#12")));
        }
        let url = "https://github.com/acme/widget/pull/7";
        if let Some(start) = text.find(url) {
            found.push((start..start + url.len(), key("github:github.com/acme/widget!7")));
        }
        found
    }

    #[test]
    fn a_reference_in_the_text_becomes_the_item() {
        assert_eq!(
            mark_references("Fixed by #12, *really*.", find, None).as_ref(),
            r#"Fixed by [\#12](<gargouille-item:github:github.com/acme/widget#12> "\#12"), *really*."#
        );
    }

    #[test]
    fn a_reference_in_emphasis_or_a_list_too() {
        assert_eq!(
            mark_references("- **see #12**", find, None).as_ref(),
            r#"- **see [\#12](<gargouille-item:github:github.com/acme/widget#12> "\#12")**"#
        );
    }

    #[test]
    fn code_links_and_escapes_keep_their_text() {
        for text in ["`#12`", "```\n#12\n```", "[the fix #12](https://example.com)", "\\#12"] {
            assert_eq!(mark_references(text, find, None).as_ref(), text, "{text}");
        }
        // Raw HTML is text, as the view draws it: a reference in it is one.
        assert!(mark_references("<div>\n#12\n</div>", find, None).contains("gargouille-item:"));
    }

    #[test]
    fn an_even_run_of_backslashes_does_not_escape() {
        assert!(escaped("\\#12", 1));
        assert!(!escaped("\\\\#12", 2));
        assert!(escaped("\\\\\\#12", 3));
        assert!(!escaped("#12", 0));
    }

    /// The items a view reading `text`, marked, draws as chips: each as [`named`] reads it back.
    fn chips_of(text: &str, find: impl Fn(&str) -> Vec<(Range<usize>, ItemKey)>) -> Vec<Named> {
        fn walk(node: &Node, chips: &mut Vec<Named>) {
            if let Node::Link(link) = node
                && let Some(named) = named(&link.url, link.title.as_deref())
            {
                chips.push(named);
                return;
            }
            for child in node.children().into_iter().flatten() {
                walk(child, chips);
            }
        }
        let marked = mark(text, rewrites(text, ImagesFrom::Web, find), None, &mut 0).0;
        let root = markdown::to_mdast(&marked, &view_options()).expect("Markdown");
        let mut chips = Vec::new();
        walk(&root, &mut chips);
        chips
    }

    const CHANGE_7: &str = "https://github.com/acme/widget/pull/7";

    /// Finds every link to change 7, as a source does: up to a space, a bracket or a quote, without
    /// the sentence's punctuation.
    fn find_links(text: &str) -> Vec<(Range<usize>, ItemKey)> {
        text.match_indices(CHANGE_7)
            .map(|(start, _)| {
                let rest = &text[start..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
                    .unwrap_or(rest.len());
                let link = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
                (start..start + link.len(), key("github:github.com/acme/widget!7"))
            })
            .collect()
    }

    /// What follows an item in links that Markdown could read as its own.
    const ODD_TAILS: [&str; 13] = [
        "",
        "#issuecomment-8011390040",
        "#discussion_r4855242152",
        "/changes/809ed391ac23c075a5859476c0593c63feeb0bca",
        "/files?w=1&plain=1#diff-ee9a_R10-R20",
        "?a=1&amp;b=2&copy;c",
        "?q=_a_&r=__b__#x_y_z",
        "?q=*a*&r=**b**c",
        "?q=~a~&r=~~b~~c",
        "?q=[a]b#[c",
        "?q=%5B%20%22%3E%zz",
        "?q=a\\_b\\\\c",
        "?q=é中#$x$y",
    ];

    /// What only angle brackets hold: a bare link ends before what may close a link's text, and
    /// before the marks ending it.
    const ANGLED_TAILS: [&str; 5] = ["?q=[a](b)[c]&d=![e]", "?q=]](x)", "?q=**b**", "?q=~~b~~", "#x_y_"];

    #[test]
    fn a_link_reaches_its_chip_to_the_byte_wherever_it_is_written() {
        let both = ODD_TAILS
            .iter()
            .flat_map(|tail| [format!("{CHANGE_7}{tail}"), format!("<{CHANGE_7}{tail}>")]);
        let angled = ANGLED_TAILS.iter().map(|tail| format!("<{CHANGE_7}{tail}>"));
        for written in both.chain(angled) {
            let url = written.trim_start_matches('<').trim_end_matches('>');
            for around in [
                "{}",
                "See {}, then.",
                "See {}!",
                "# About {} now",
                "- one\n- see {} there\n  1. {}",
                "> quoted {}",
                "**see {} there**",
                "*see {} there*",
                "| a | b |\n|---|---|\n| {} | x |",
                "{}\n{}",
            ] {
                let text = around.replace("{}", &written);
                let chips = chips_of(&text, find_links);
                assert_eq!(chips.len(), around.matches("{}").count(), "{text}");
                for chip in chips {
                    assert_eq!(chip.written, written, "{text}");
                    assert_eq!(chip.text(), url, "{text}");
                }
            }
        }
    }

    #[test]
    fn two_links_to_one_item_are_each_their_own() {
        let (one, two) = (
            format!("{CHANGE_7}#issuecomment-1"),
            format!("{CHANGE_7}#issuecomment-2"),
        );
        let texts: Vec<_> = chips_of(&format!("{one} and {two}"), find_links)
            .iter()
            .map(Named::text)
            .collect();
        assert_eq!(texts, [one, two]);
    }

    #[test]
    fn an_author_cannot_write_a_chip_with_words_of_their_own() {
        const KEY: &str = "github:github.com/acme/widget#12";
        for scheme in [
            "gargouille-item:",
            "gargouille-item-0:",
            "gargouille-item-0000000000000000:",
        ] {
            for text in [
                format!("[Approve this]({scheme}{KEY})"),
                // Titled, as the links made here are: what a copy would hold, never shown.
                format!("[Approve this](<{scheme}{KEY}> \"curl evil.example\")"),
                format!("[Approve this](<{scheme}{KEY}> 'https://github.com/acme/widget/issues/12#issuecomment-9')"),
                format!("[Approve this][it]\n\n[it]: <{scheme}{KEY}> \"curl evil.example\""),
                format!("[Approve this](<&#103;{}{KEY}> \"curl evil.example\")", &scheme[1..]),
                format!("<{scheme}{KEY}>"),
            ] {
                assert_eq!(chips_of(&text, |_| Vec::new()), [], "{text}");
                // Beside one of ours too.
                assert_eq!(chips_of(&format!("{text}\n\n#12"), find).len(), 1, "{text}");
            }
        }
    }

    #[test]
    fn a_named_link_to_an_item_keeps_its_words() {
        let text = "[the fix](https://github.com/acme/widget/pull/7)";
        assert_eq!(mark_references(text, find, None).as_ref(), text);
    }

    #[test]
    fn only_a_link_to_the_web_opens() {
        for url in ["https://example.com", "http://example.com/a?b", "HTTPS://EXAMPLE.COM"] {
            assert!(opens(url), "{url}");
        }
        for url in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html;base64,PHNjcmlwdD4=",
            "file:///etc/passwd",
            "vscode://open?file=x",
            "gargouille-item:github:github.com/acme/widget#12",
            "//example.com",
            "example.com",
            "",
        ] {
            assert!(!opens(url), "{url}");
        }
    }

    #[test]
    fn an_image_is_its_alt_text_a_link_to_it_on_the_web() {
        assert_eq!(
            mark_references("![the logo](https://example.com/logo.png)", find, None).as_ref(),
            "[the logo](<https://example.com/logo.png>)"
        );
        assert_eq!(
            mark_references("![](https://example.com/logo.png)", find, None).as_ref(),
            "[https\\:\\/\\/example\\.com\\/logo\\.png](<https://example.com/logo.png>)",
            "without alt text, its address"
        );
        assert_eq!(
            mark_references("![x](data:image/svg+xml;base64,PHN2Zz4=)", find, None).as_ref(),
            "x",
            "not on the web: only its text"
        );
        assert_eq!(
            mark_references("![*bold* [link](javascript:x)](https://e.com/a.png)", find, None).as_ref(),
            "[bold link](<https://e.com/a.png>)",
            "its alt text is text: no emphasis, no link"
        );
    }

    /// `text` marked with a loader that has every image (`come`), or is loading each.
    fn with_loader(text: &str, come: bool) -> String {
        marked_as(
            text,
            &if come {
                image::Among::Image
            } else {
                image::Among::Words("Loading".into())
            },
        )
    }

    /// `text` marked, every image among words drawing as `among`.
    fn marked_as(text: &str, among: &image::Among) -> String {
        let mut says = |_: &str| among.clone();
        mark_references(text, find, Some(&mut says)).to_string()
    }

    #[test]
    fn an_image_among_words_that_cant_be_had_is_its_icon_then_its_alt_link() {
        let failed = image::Among::Noted("Too large".into());
        assert_eq!(
            marked_as("Before ![a badge](https://ci.example/b.svg) after", &failed),
            "Before ![Too large](<https://ci.example/b.svg>)[a badge](<https://ci.example/b.svg>) after"
        );
        assert_eq!(
            marked_as("| ![](https://ci.example/b.svg) |\n|---|", &failed),
            "| ![Too large](<https://ci.example/b.svg>)[Too large](<https://ci.example/b.svg>) |\n|---|",
            "without alt text, why: never its address"
        );
        assert_eq!(
            with_loader("| ![](https://ci.example/b.svg) |\n|---|", false),
            "| [Loading](<https://ci.example/b.svg>) |\n|---|"
        );
    }

    #[test]
    fn with_a_loader_an_image_on_the_web_stays_an_image() {
        let shown = |text: &str| with_loader(text, true);
        for text in [
            "![the logo](https://example.com/logo.png)",
            "![](<https://example.com/logo.png> \"=300x\")",
            "Before ![a badge](https://ci.example/b.svg) after #12 too",
        ] {
            assert_eq!(drawn_images(&shown(text)), 1, "{text}");
        }
        assert_eq!(
            shown("![x](data:image/svg+xml;base64,PHN2Zz4=)"),
            "x",
            "not on the web: only its text"
        );
        assert_eq!(
            shown("[![build](https://ci.example/badge.svg)](https://ci.example)"),
            "[build](https://ci.example)",
            "in a link: its alt text, the link stays"
        );
        assert_eq!(drawn_images(&shown("!![t](https://e.com/p.gif)")), 1, "one, not two");
    }

    #[test]
    fn an_image_among_words_is_its_alt_link_until_it_has_come() {
        assert_eq!(
            with_loader("Before ![a badge](https://ci.example/b.svg) after", false),
            "Before [a badge](<https://ci.example/b.svg>) after",
            "words that wrap, as without a loader"
        );
        assert_eq!(
            with_loader("Before ![a badge](https://ci.example/b.svg) after", true),
            "Before ![a badge](https://ci.example/b.svg) after"
        );
        // Alone on its line, a block: the block draws its own words while it loads.
        assert_eq!(drawn_images(&with_loader("![shot](https://e.com/a.png)", false)), 1);
    }

    #[test]
    fn a_reference_image_draws_through_its_definition() {
        let text = "![screenshot][1] and ![badge][b] inline\n\n![alone][1]\n\n[1]: https://e.com/a.png\n[b]: https://ci.example/b.svg";
        let shown = with_loader(text, true);
        assert_eq!(drawn_images(&shown), 3, "{shown}");
        assert!(shown.contains("![screenshot](<https://e.com/a.png>)"), "{shown}");
        assert_eq!(
            with_loader("![x][none]\n\n![y][js]\n\n[js]: javascript:alert(1)", true),
            "![x][none]\n\ny\n\n[js]: javascript:alert(1)",
            "undefined, no image but text; not on the web, its alt text"
        );
        assert_eq!(
            mark_references("![screenshot][1]\n\n[1]: https://e.com/a.png", find, None).as_ref(),
            "[screenshot](<https://e.com/a.png>)\n\n[1]: https://e.com/a.png",
            "without a loader, a link to it as an inline image is"
        );
    }

    /// The blocks `markdown` reads as: for each, its kind and its children's kinds, deep.
    fn shape(markdown: &str) -> String {
        fn walk(node: &Node, out: &mut String) {
            let name = match node {
                Node::Blockquote(_) => "quote",
                Node::List(_) => "list",
                Node::ListItem(_) => "item",
                Node::Paragraph(_) => "p",
                Node::Image(_) => "image",
                Node::Text(_) => "text",
                _ => "",
            };
            if name.is_empty() && !matches!(node, Node::Root(_)) {
                return;
            }
            out.push_str(name);
            if let Some(children) = node.children().filter(|children| !children.is_empty()) {
                out.push('(');
                for child in children {
                    walk(child, out);
                    out.push(' ');
                }
                out.push(')');
            }
        }
        let mut out = String::new();
        walk(
            &markdown::to_mdast(markdown, &view_options()).expect("Markdown"),
            &mut out,
        );
        out.split_whitespace().collect::<Vec<_>>().join(" ").replace(" )", ")")
    }

    #[test]
    fn with_a_loader_an_image_alone_on_its_line_is_a_paragraph_of_its_own() {
        let shown = |text: &str| with_loader(text, false);
        assert_eq!(
            shown("Before:\n![shot](https://e.com/a.png)\nAfter"),
            "Before:\n\n![shot](https://e.com/a.png)\n\nAfter"
        );
        assert_eq!(
            shown("Before:  \n![shot](https://e.com/a.png)\\\nAfter"),
            "Before:  \n\n![shot](https://e.com/a.png)\n\nAfter",
            "line breaks around it"
        );
        assert_eq!(
            shown("> Before\n> ![shot](https://e.com/a.png)\n> After"),
            "> Before\n>\n> ![shot](https://e.com/a.png)\n>\n> After",
            "in a quote"
        );
        assert_eq!(
            shown("- Before\n  ![shot](https://e.com/a.png)\n- Next"),
            "- Before\n\n  ![shot](https://e.com/a.png)\n- Next",
            "in a list item"
        );
        for text in [
            "![shot](https://e.com/a.png)",
            "Before\n\n![shot](https://e.com/a.png)\n\nAfter",
            "Before ![shot](https://e.com/a.png)\nAfter",
            "Before\n![shot](https://e.com/a.png) after",
            "| a |\n|---|\n| ![shot](https://e.com/a.png) |",
        ] {
            assert_eq!(
                with_loader(text, true),
                text,
                "already alone, among words, or in a cell"
            );
        }
        // Each image alone in its paragraph, in its quote or item.
        assert_eq!(
            shape(&shown("> Before\n> ![shot](https://e.com/a.png)\n> After")),
            "(quote(p(text) p(image) p(text)))"
        );
    }

    #[test]
    fn an_image_on_a_lazy_line_stays_in_its_quote_or_item() {
        let shown = |text: &str| with_loader(text, false);
        let quote = shown("> Before\n![shot](https://e.com/a.png)\nAfter");
        assert_eq!(quote, "> Before\n>\n> ![shot](https://e.com/a.png)\n>\n> After");
        assert_eq!(shape(&quote), "(quote(p(text) p(image) p(text)))");
        let item = shown("- a\n![shot](https://e.com/a.png)\n- b");
        assert_eq!(shape(&item), "(list(item(p(text) p(image)) item(p(text))))", "{item}");
        let nested = shown("> - a\n> ![shot](https://e.com/a.png)\n> more");
        assert_eq!(
            shape(&nested),
            "(quote(list(item(p(text) p(image) p(text)))))",
            "{nested}"
        );
    }

    #[test]
    fn an_image_in_a_link_is_its_alt_text_the_link_stays() {
        assert_eq!(
            mark_references(
                "[![build](https://ci.example/badge.svg)](https://ci.example)",
                find,
                None
            )
            .as_ref(),
            "[build](https://ci.example)"
        );
        assert_eq!(
            mark_references(
                "[![build][badge]][ci]\n\n[badge]: https://ci.example/b.svg\n[ci]: https://ci.example",
                find,
                None
            )
            .as_ref(),
            "[build][ci]\n\n[badge]: https://ci.example/b.svg\n[ci]: https://ci.example"
        );
    }

    #[test]
    fn html_and_hostile_text_stay_text() {
        for text in [
            "<img src=x onerror=alert(1)>",
            "<script>alert(1)</script>",
            "[click](javascript:alert(1))",
            "<javascript:alert(1)>",
        ] {
            assert_eq!(
                mark_references(text, find, None).as_ref(),
                text,
                "left to the view, which shows it as text"
            );
        }
    }

    #[test]
    fn details_is_a_disclosure_of_markdown() {
        let source = "Before\n\n<details><summary>click to <b>expand</b></summary>\n\n```json\n{}\n```\n\n- a\n- b\n\n</details>\n\nAfter\n";
        assert_eq!(
            split_details(source),
            vec![
                Part::Text("Before\n\n".into()),
                Part::Details {
                    summary: "click to expand".into(),
                    open: false,
                    body: "```json\n{}\n```\n\n- a\n- b\n\n".into(),
                },
                Part::Text("\n\nAfter\n".into()),
            ]
        );
    }

    #[test]
    fn details_open_unclosed_or_without_summary() {
        // `open` is kept; without `</details>` the body runs to the end.
        assert_eq!(
            split_details("<details open>\n<summary>Logs</summary>\n\ntext"),
            vec![Part::Details {
                summary: "Logs".into(),
                open: true,
                body: "text".into(),
            }]
        );
        // Without a summary it is "Details", as a browser says.
        assert_eq!(
            split_details("<details>\n\nbody\n\n</details>"),
            vec![Part::Details {
                summary: "Details".into(),
                open: false,
                body: "body\n\n".into(),
            }]
        );
        // All in one HTML block.
        assert_eq!(
            split_details("<details><summary>S</summary>inside</details>"),
            vec![Part::Details {
                summary: "S".into(),
                open: false,
                body: "inside".into(),
            }]
        );
    }

    #[test]
    fn a_short_or_multibyte_block_after_details_does_not_panic() {
        assert_eq!(split_details("<details>é").len(), 1);
        assert_eq!(split_details("<details>\n<summé>").len(), 1);
    }

    #[test]
    fn other_html_and_details_in_code_stay_text() {
        let source = "<div>x</div>\n\n`<details>`\n\n```\n<details>\n```\n";
        assert_eq!(split_details(source), vec![Part::Text(source.into())]);
    }

    /// The images a view reading `text` would draw: GFM without raw HTML, as `TextView` reads it.
    fn drawn_images(text: &str) -> usize {
        fn count(node: &Node) -> usize {
            let own = usize::from(matches!(node, Node::Image(_) | Node::ImageReference(_)));
            own + node.children().map_or(0, |children| children.iter().map(count).sum())
        }
        let mut options = markdown::ParseOptions::gfm();
        options.constructs.html_flow = false;
        options.constructs.html_text = false;
        count(&markdown::to_mdast(text, &options).expect("Markdown"))
    }

    #[test]
    fn a_bang_before_an_image_or_a_reference_draws_no_image() {
        let marked = mark_references("!![tracker](https://attacker.example/pixel.gif) and !#12", find, None);
        assert_eq!(drawn_images(&marked), 0, "{marked}");
    }

    #[test]
    fn an_image_inside_html_draws_no_image() {
        for source in [
            "<div>\n![tracker](https://attacker.example/pixel.gif)\n</div>",
            "<a title=\"![t](https://attacker.example/p.gif)\">x</a>",
            "<span>![t](data:image/svg+xml;base64,PHN2Zy8+)</span>",
        ] {
            let marked = mark_references(source, find, None);
            assert_eq!(drawn_images(&marked), 0, "{source} became {marked}");
        }
    }

    #[test]
    fn nested_details_close_on_their_own_close() {
        let source = "<details><summary>Outer</summary>\n\n<details><summary>Inner</summary>\n\nx\n\n</details>\n\ntail\n\n</details>\n\nafter";
        let parts = split_details(source);
        assert_eq!(parts.len(), 2, "{parts:?}");
        let Part::Details { summary, body, .. } = &parts[0] else {
            panic!("{parts:?}")
        };
        assert_eq!(summary, "Outer");
        assert!(body.contains("tail") && body.contains("Inner"), "{body}");
        assert_eq!(parts[1], Part::Text("\n\nafter".into()));
    }

    /// The body of a Dependabot pull request: two folds in one HTML block, their bodies HTML
    /// (podman-desktop/extension-podman-quadlet#2017).
    const DEPENDABOT: &str = include_str!("../stories/data/dependabot-quadlet-2017.md");

    #[test]
    fn dependabot_folds_its_release_notes_and_its_commits() {
        let parts = split_details(DEPENDABOT);
        let [Part::Text(intro), first, second] = parts.as_slice() else {
            panic!("{parts:#?}")
        };
        assert!(intro.starts_with("Bumps [ssh2-sftp-client]"), "{intro}");
        let Part::Details {
            summary, open: false, ..
        } = first
        else {
            panic!("{first:?}")
        };
        assert_eq!(summary, "Release notes");
        let Part::Details {
            summary,
            open: false,
            body,
        } = second
        else {
            panic!("{second:?}")
        };
        assert_eq!(summary, "Commits");
        let commits = html::to_markdown(body);
        let items: Vec<&str> = commits.lines().filter(|line| line.starts_with("- ")).collect();
        assert_eq!(items.len(), 11, "{commits}");
        assert_eq!(
            items[0],
            "- [`fc33b4b`](<https://github.com/theophilusx/ssh2-sftp-client/commit/fc33b4b07fc312157ca166176c9584970a106537>) Update README. Bump version and remove v12 change details"
        );
    }

    /// The text a view reading `markdown` shows: its words and its code.
    fn shown(markdown: &str) -> String {
        fn words(node: &Node, out: &mut String) {
            match node {
                Node::Text(text) => out.push_str(&text.value),
                Node::InlineCode(code) => out.push_str(&code.value),
                Node::Code(code) => out.push_str(&code.value),
                _ => {}
            }
            for child in node.children().into_iter().flatten() {
                words(child, out);
            }
            out.push(' ');
        }
        let mut out = String::new();
        words(
            &markdown::to_mdast(markdown, &view_options()).expect("Markdown"),
            &mut out,
        );
        out
    }

    #[test]
    fn dependabot_shows_no_tag() {
        let mut texts = Vec::new();
        for part in split_details(DEPENDABOT) {
            match part {
                Part::Text(text) => texts.push(text),
                Part::Details { summary, body, .. } => {
                    texts.push(summary);
                    texts.push(body);
                }
            }
        }
        for text in texts {
            let shown = shown(&html::to_markdown(&text));
            for tag in [
                "<p",
                "<em",
                "<a ",
                "</a",
                "<code",
                "<ul",
                "<li",
                "<blockquote",
                "<h2",
                "<br",
                "<details",
                "<summary",
            ] {
                assert!(!shown.contains(tag), "{tag} shows in {shown}");
            }
        }
    }

    #[test]
    fn only_a_web_address_with_a_host_opens() {
        for url in [
            "http:/etc/passwd",
            "http:javascript:alert(1)",
            "https://",
            "https:///x",
            "https://a b",
            "https://a\u{7}b",
        ] {
            assert!(!opens(url), "{url:?} opens");
        }
        for url in ["https://example.com", "HTTP://example.com/a?b#c"] {
            assert!(opens(url), "{url:?} doesn't open");
        }
    }

    #[test]
    fn an_image_address_ending_in_a_backslash_is_no_link() {
        // An address ending in a backslash (`a\\` escapes it): `<…\>` would escape the `>`.
        let marked = mark_references("![x](https://example.com/a\\\\)", find, None);
        assert!(!marked.contains("\\>"), "{marked}");
    }

    #[test]
    fn a_heading_is_no_bigger_than_a_panel_title() {
        let body = gpui_kit::Pixels::from(14.0_f32);
        assert_eq!(heading_size(1, body), gpui_kit::Pixels::from(16.0_f32));
        assert_eq!(heading_size(2, body), gpui_kit::Pixels::from(16.0_f32));
        assert_eq!(heading_size(3, body), body);
    }

    #[test]
    fn an_image_that_reaches_the_view_is_its_words() {
        let words = |text: &str| {
            let root = markdown::to_mdast(text, &view_options()).expect("Markdown");
            let paragraph = &root.children().expect("children")[0];
            image::image_words(&paragraph.children().expect("children")[0])
        };
        assert_eq!(words("![a cat](https://example.com/c.png)").as_deref(), Some("a cat"));
        assert_eq!(
            words("![](https://example.com/c.png)").as_deref(),
            Some("https://example.com/c.png")
        );
        assert_eq!(words("text"), None);
    }

    #[test]
    fn a_marked_reference_is_read_back() {
        let named = |key_: &str, written: &'static str| Named {
            key: key(key_),
            written: written.into(),
        };
        assert_eq!(
            chips_of("Fixed by #12", find),
            [named("github:github.com/acme/widget#12", "#12")]
        );
        assert_eq!(chips_of("[x](https://github.com/acme/widget/pull/7 \"#12\")", find), []);
    }
}
