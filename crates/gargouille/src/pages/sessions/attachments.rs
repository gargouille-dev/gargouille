//! What the user attaches to a message in a session's composer: an image pasted, files dropped
//! or picked in the system's file chooser. Each shows as a
//! chip saying how it will go to the agent (as an image, embedded, as a link), from what the
//! agent takes ([`Attachment::delivery`] with the session's [`PromptSupport`]), or what keeps it
//! from going, before anything is sent: the agent does not take it, it is too large, or the
//! message would be. A file is looked at off the UI thread as the engine will read it
//! ([`look_at_file`]); a pasted image of a type models do not take is converted to PNG. The engine
//! sends them ([`Engine::send`]).
//!
//! [`Engine::send`]: gargouille_engine::Engine::send

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gargouille_engine::look_at_file;
use gargouille_model::agent::{
    Attachment, Delivery, MAX_ATTACHMENT_BYTES, MAX_PROMPT_BYTES, PromptBlock, PromptSupport, Undeliverable, uri_name,
};
use gargouille_ui::tokens::ControlSize;
use gargouille_ui::{Attached, AttachmentChip, Button, ButtonVariant, Composer, IconName};
use gpui_kit::{
    App, AppContext as _, Context, ElementId, Entity, EventEmitter, Image, ImageFormat, ImageSource, PathPromptOptions,
    SharedString, Task,
};

use crate::common::words::{bytes_said, text};
use crate::parts::images::Origin;
use crate::parts::images::preview::{Gallery, Shows};

/// What is known of an attachment before it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// Being looked at (a file), or converted (a pasted image).
    Looking,
    /// Its size in bytes, and the image type its bytes hold (a file named as an image whose
    /// bytes are one; a pasted image).
    Known { bytes: u64, image: Option<&'static str> },
    /// Not a file: a folder, a device.
    NotAFile,
    /// It cannot be read (or converted): why.
    Unreadable(String),
}

/// One attachment of the next message.
#[derive(Clone)]
pub struct Pending {
    id: u64,
    attachment: Attachment,
    name: SharedString,
    kind: SharedString,
    preview: Option<ImageSource>,
    found: Found,
}

impl std::fmt::Debug for Pending {
    /// Its attachment as the model prints it (an image's size, never its bytes), no preview.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("id", &self.id)
            .field("attachment", &self.attachment)
            .field("found", &self.found)
            .finish_non_exhaustive()
    }
}

impl Pending {
    /// What goes to the engine.
    #[must_use]
    pub fn attachment(&self) -> &Attachment {
        &self.attachment
    }

    /// Its name, as its chip says it.
    #[must_use]
    pub fn name(&self) -> &SharedString {
        &self.name
    }

    /// How it goes to an agent taking `support`, as far as is known: a file named as an image
    /// whose bytes are none goes as any other file.
    fn delivery(&self, support: PromptSupport) -> Result<Delivery, Undeliverable> {
        match (&self.attachment, &self.found) {
            // Converted to PNG once looked at: only whether the agent takes images matters.
            (Attachment::Image { .. }, Found::Looking) if support.image => Ok(Delivery::Image),
            (Attachment::File { .. }, Found::Known { image, .. }) => Ok(Delivery::file(support, image.is_some())),
            (attachment, _) => attachment.delivery(support),
        }
    }

    /// The bytes it adds to the prompt when it goes to an agent taking `support`: a link is not
    /// read, so none; unknown while it is looked at.
    fn whole_bytes(&self, support: PromptSupport) -> u64 {
        match (&self.found, self.delivery(support)) {
            (Found::Known { bytes, .. }, Ok(Delivery::Image | Delivery::Embedded)) => *bytes,
            _ => 0,
        }
    }

    /// What keeps it alone from going to an agent taking `support` (unknown: `None`), in words;
    /// `None` when nothing does, as far as is known before sending.
    fn problem(&self, support: Option<PromptSupport>) -> Option<SharedString> {
        match &self.found {
            Found::NotAFile => return Some(text("session.attachment.not_a_file")),
            Found::Unreadable(why) => {
                return Some(
                    rust_i18n::t!("session.attachment.unreadable", why = why)
                        .into_owned()
                        .into(),
                );
            }
            Found::Looking | Found::Known { .. } => {}
        }
        let support = support?;
        match self.delivery(support) {
            Ok(_) => {}
            Err(Undeliverable::ImagesNotTaken) => return Some(text("session.attachment.no_images")),
            Err(Undeliverable::ImageType(_)) => {
                return Some(
                    rust_i18n::t!("session.attachment.image_type", kind = self.kind)
                        .into_owned()
                        .into(),
                );
            }
        }
        let bytes = self.whole_bytes(support);
        (bytes > MAX_ATTACHMENT_BYTES as u64).then(|| {
            rust_i18n::t!(
                "session.attachment.too_large",
                size = bytes_said(bytes),
                limit = bytes_said(MAX_ATTACHMENT_BYTES as u64)
            )
            .into_owned()
            .into()
        })
    }

    /// What it is and how it goes to an agent taking `support` (unknown: left out): "PNG · 240 KB
    /// · as an image".
    fn detail(&self, support: Option<PromptSupport>) -> SharedString {
        let size = match self.found {
            Found::Known { bytes, .. } => Some(bytes),
            _ => None,
        };
        let how = support.and_then(|support| self.delivery(support).ok()).map(how_said);
        detail(&self.kind, size, how)
    }

    /// The image it is, to open: one pasted, or a file whose bytes are one, once looked at.
    fn image(&self) -> Option<Shows> {
        if !matches!(self.found, Found::Known { image: Some(_), .. }) {
            return None;
        }
        let origin = match (&self.attachment, &self.preview) {
            (Attachment::File { path }, _) => Origin::File(path.clone()),
            (Attachment::Image { .. }, Some(ImageSource::Image(image))) => Origin::Held(Arc::clone(image)),
            (Attachment::Image { .. }, _) => return None,
        };
        Some(Shows::Image {
            name: self.name.clone(),
            origin,
        })
    }

    /// Its chip, for an agent taking `support`, saying `problem` when something keeps it from
    /// going ([`Attachments::problems`]).
    #[must_use]
    pub fn chip(&self, support: Option<PromptSupport>, problem: Option<SharedString>) -> AttachmentChip {
        let id = ElementId::Name(format!("session-attachment-{}", self.id).into());
        let chip = match &self.preview {
            Some(preview) => AttachmentChip::image(id, self.name.clone(), preview.clone()),
            None => AttachmentChip::file(id, self.name.clone()),
        };
        match problem {
            Some(problem) => chip.problem(problem),
            None => chip.detail(self.detail(support)),
        }
    }
}

/// `composer` taking what `attachments` holds, for an agent taking `support` (`None`: not known
/// yet, as a draft's agent before it starts), the message's text `written` bytes long: pasted,
/// dropped or picked with its button (`attach`), each a chip saying how it goes or why it cannot,
/// removed with its ×, an image opened large with its thumbnail; Send blocked, saying why, while one cannot go.
pub(crate) fn attach_to(
    composer: Composer,
    attachments: &Entity<Attachments>,
    support: Option<PromptSupport>,
    written: usize,
    attach: &'static str,
    cx: &App,
) -> Composer {
    let problems = attachments.read(cx).problems(support, written);
    // Its images open together, a thumbnail on its own.
    let gallery = Gallery::new(attachments.read(cx).pending().iter().filter_map(Pending::image));
    let mut place = 0;
    let chips: Vec<_> = attachments
        .read(cx)
        .pending()
        .iter()
        .zip(problems)
        .enumerate()
        .map(|(index, (pending, problem))| {
            let label = rust_i18n::t!("session.attachment.remove", name = pending.name()).into_owned();
            let attachments = attachments.clone();
            // The composer keeps the keyboard's place.
            let chip = pending.chip(support, problem);
            let chip = if pending.image().is_some() {
                let (gallery, at) = (gallery.clone(), place);
                place += 1;
                chip.on_open(
                    rust_i18n::t!("session.attachment.open", name = pending.name()).into_owned(),
                    move |_, window, cx| gallery.open(at, 0, window, cx),
                )
            } else {
                chip
            };
            chip.on_remove(label, move |_, _, cx| {
                attachments.update(cx, |attachments, cx| attachments.remove(index, cx));
            })
        })
        .collect();
    let choosing = attachments.clone();
    let button = Button::icon(attach, IconName::Plus, text("session.composer.attach"))
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .on_click(move |_, _, cx| choosing.update(cx, |attachments, cx| attachments.choose(cx)));
    let mut composer = composer.takes_attachments(true).attach_button(button);
    // While one cannot go, Send says why instead of sending.
    if let Some(refusal) = attachments.read(cx).refusal(support, written) {
        composer = composer.send_blocked(refusal);
    }
    composer.attachments(super::start::fold_labels(), chips)
}

/// What a message being written has attached, in order. Its owner shows the chips and sends
/// what it takes.
#[derive(Default)]
pub struct Attachments {
    pending: Vec<Pending>,
    next: u64,
    /// Files being looked at, images being converted, by attachment.
    looking: HashMap<u64, Task<()>>,
    /// The file chooser, while it is open.
    choosing: Option<Task<()>>,
    /// Why the file chooser failed, until the next is opened.
    error: Option<SharedString>,
}

/// Its attachments changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachmentsChanged;

impl EventEmitter<AttachmentsChanged> for Attachments {}

impl Attachments {
    /// What is attached, in order.
    #[must_use]
    pub fn pending(&self) -> &[Pending] {
        &self.pending
    }

    /// Why the file chooser failed, when it did.
    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// What keeps each attachment from going with a message of `text_bytes` bytes of text to an
    /// agent taking `support`, in order: its own problem, else, for the first that the message
    /// has no room left for (what goes whole before it and the text counted, as the engine
    /// counts them), that the message would be too large.
    #[must_use]
    pub fn problems(&self, support: Option<PromptSupport>, text_bytes: usize) -> Vec<Option<SharedString>> {
        let mut used = text_bytes as u64;
        let mut full = false;
        self.pending
            .iter()
            .map(|pending| {
                if let Some(problem) = pending.problem(support) {
                    return Some(problem);
                }
                let support = support?;
                used += pending.whole_bytes(support);
                (!full && used > MAX_PROMPT_BYTES as u64).then(|| {
                    full = true;
                    rust_i18n::t!(
                        "session.attachment.message_too_large",
                        size = bytes_said(used),
                        limit = bytes_said(MAX_PROMPT_BYTES as u64)
                    )
                    .into_owned()
                    .into()
                })
            })
            .collect()
    }

    /// The first attachment that cannot go with a message of `text_bytes` bytes of text to an
    /// agent taking `support`, and why, said for the user: what Send says instead of sending.
    #[must_use]
    pub fn refusal(&self, support: Option<PromptSupport>, text_bytes: usize) -> Option<SharedString> {
        self.pending
            .iter()
            .zip(self.problems(support, text_bytes))
            .find_map(|(pending, why)| {
                Some(
                    rust_i18n::t!("session.attachment.refused", name = pending.name, why = why?)
                        .into_owned()
                        .into(),
                )
            })
    }

    /// Attaches what the composer was given: an image pasted, files dropped or copied.
    pub fn attach(&mut self, attached: Vec<Attached>, cx: &mut Context<Self>) {
        for attached in attached {
            match attached {
                Attached::Image(image) => self.pasted(image, cx),
                Attached::File(path) => self.file(path, cx),
            }
        }
        cx.emit(AttachmentsChanged);
        cx.notify();
    }

    /// Opens the system's file chooser: the files picked are
    /// attached.
    pub fn choose(&mut self, cx: &mut Context<Self>) {
        if self.choosing.is_some() {
            return;
        }
        self.error = None;
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(text("session.attachment.choose")),
        });
        self.choosing = Some(cx.spawn(async move |attachments, cx| {
            let chosen = chosen.await;
            let _ = attachments.update(cx, |attachments, cx| {
                attachments.choosing = None;
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        attachments.attach(paths.into_iter().map(Attached::File).collect(), cx);
                    }
                    // Dismissed.
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(error)) => {
                        attachments.error = Some(
                            rust_i18n::t!("session.attachment.chooser_failed", why = error.to_string())
                                .into_owned()
                                .into(),
                        );
                        cx.emit(AttachmentsChanged);
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Removes attachment `index`.
    pub fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.pending.len() {
            let removed = self.pending.remove(index);
            self.looking.remove(&removed.id);
            cx.emit(AttachmentsChanged);
            cx.notify();
        }
    }

    /// Takes every attachment, to send them: none is left.
    pub fn take(&mut self, cx: &mut Context<Self>) -> Vec<Pending> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        self.looking.clear();
        cx.emit(AttachmentsChanged);
        cx.notify();
        std::mem::take(&mut self.pending)
    }

    /// Puts back `pending`, taken to be sent and not sent, before what was attached since. Each
    /// file is looked at again: it may have changed or gone since (why the engine refused it).
    pub fn put_back(&mut self, pending: Vec<Pending>, cx: &mut Context<Self>) {
        if pending.is_empty() {
            return;
        }
        for pending in &pending {
            if let Attachment::File { path } = &pending.attachment {
                self.look(pending.id, path.clone(), cx);
            }
        }
        let since = std::mem::replace(&mut self.pending, pending);
        self.pending.extend(since);
        for pending in &mut self.pending {
            if self.looking.contains_key(&pending.id) {
                pending.found = Found::Looking;
                pending.preview = None;
            }
        }
        cx.emit(AttachmentsChanged);
        cx.notify();
    }

    fn id(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// Attaches a pasted image: one of a type models do not take (SVG, BMP, TIFF…) converted to
    /// PNG first, off the UI thread.
    fn pasted(&mut self, image: Arc<Image>, cx: &mut Context<Self>) {
        let id = self.id();
        let mime_type = image.format.mime_type();
        let taken = matches!(
            image.format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp
        );
        let found = if taken {
            Found::Known {
                bytes: image.bytes.len() as u64,
                image: Some(mime_type),
            }
        } else {
            let renderer = cx.svg_renderer();
            let source = Arc::clone(&image);
            let converted = cx.background_spawn(async move { to_png(&source, renderer) });
            self.looking.insert(
                id,
                cx.spawn(async move |attachments, cx| {
                    let converted = converted.await;
                    let _ = attachments.update(cx, |attachments, cx| attachments.converted(id, converted, cx));
                }),
            );
            Found::Looking
        };
        self.pending.push(Pending {
            id,
            attachment: Attachment::Image {
                data: image.bytes.as_slice().into(),
                mime_type: mime_type.to_owned(),
            },
            name: text("session.attachment.pasted"),
            kind: mime_kind(mime_type),
            preview: Some(ImageSource::Image(image)),
            found,
        });
    }

    /// Pasted image `id` converted to PNG (`converted`), or why it could not be.
    fn converted(&mut self, id: u64, converted: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        self.looking.remove(&id);
        let Some(pending) = self.pending.iter_mut().find(|pending| pending.id == id) else {
            return;
        };
        match converted {
            Ok(png) => {
                pending.found = Found::Known {
                    bytes: png.len() as u64,
                    image: Some("image/png"),
                };
                pending.preview = Some(ImageSource::Image(Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    png.clone(),
                ))));
                pending.attachment = Attachment::Image {
                    data: png.into(),
                    mime_type: "image/png".to_owned(),
                };
                pending.kind = mime_kind("image/png");
            }
            Err(why) => pending.found = Found::Unreadable(why),
        }
        cx.emit(AttachmentsChanged);
        cx.notify();
    }

    /// Attaches the file at `path`, then looks at it off the UI thread.
    fn file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let id = self.id();
        let name: SharedString = path
            .file_name()
            .map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
            .into();
        self.look(id, path.clone(), cx);
        self.pending.push(Pending {
            id,
            attachment: Attachment::File { path },
            kind: path_kind(&name),
            name,
            preview: None,
            found: Found::Looking,
        });
    }

    /// Looks at attachment `id`'s file at `path` as the engine will read it ([`look_at_file`]):
    /// its size, whether it is a file at all, whether its bytes are an image. Its thumbnail is
    /// drawn only once they are one, small enough to go whole: never a whole file of any size,
    /// nor a named pipe, read for it.
    fn look(&mut self, id: u64, path: PathBuf, cx: &mut Context<Self>) {
        let looked = cx.background_spawn({
            let path = path.clone();
            async move {
                match look_at_file(&path) {
                    Ok(looked) => Found::Known {
                        bytes: looked.bytes,
                        image: looked.image,
                    },
                    Err(_) if std::fs::metadata(&path).is_ok_and(|metadata| !metadata.is_file()) => Found::NotAFile,
                    Err(why) => Found::Unreadable(why),
                }
            }
        });
        self.looking.insert(
            id,
            cx.spawn(async move |attachments, cx| {
                let found = looked.await;
                let _ = attachments.update(cx, |attachments, cx| {
                    attachments.looking.remove(&id);
                    if let Some(pending) = attachments.pending.iter_mut().find(|pending| pending.id == id) {
                        pending.preview =
                            matches!(found, Found::Known { image: Some(_), .. }).then(|| ImageSource::from(path));
                        pending.found = found;
                        cx.emit(AttachmentsChanged);
                        cx.notify();
                    }
                });
            }),
        );
    }
}

/// `pasted` as PNG: decoded as gpui draws it (an SVG rendered), its first frame encoded.
fn to_png(pasted: &Image, renderer: gpui_kit::SvgRenderer) -> Result<Vec<u8>, String> {
    let decoded = pasted.to_image_data(renderer).map_err(|error| error.to_string())?;
    let size = decoded.size(0);
    let (width, height) = (
        u32::try_from(size.width.0).map_err(|error| error.to_string())?,
        u32::try_from(size.height.0).map_err(|error| error.to_string())?,
    );
    // gpui keeps frames as BGRA.
    let mut rgba = decoded.as_bytes(0).ok_or("no frame")?.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let mut png = Vec::new();
    image::write_buffer_with_format(
        &mut std::io::Cursor::new(&mut png),
        &rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|error| error.to_string())?;
    Ok(png)
}

/// An attachment sent, as a message in the transcript shows it: block `index` of the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentAttachment {
    /// Its block's place in the prompt (an image's payload is read by it).
    pub index: usize,
    /// Its name.
    pub name: SharedString,
    /// What it is and how it went: "PNG · 240 KB · as an image".
    pub detail: SharedString,
    /// An image: its thumbnail is read.
    pub image: bool,
}

/// What of a prompt's `content` was an attachment, as its message shows it: an image, a resource
/// embedded other than an item given with its link (`links`, the item pages given), a link
/// to a file.
pub fn sent(content: &[PromptBlock], links: &[&str]) -> Vec<SentAttachment> {
    content
        .iter()
        .enumerate()
        .filter_map(|(index, block)| {
            let (name, kind, bytes, how, image) = match block {
                PromptBlock::Image { mime_type, uri, bytes } => (
                    uri.as_deref()
                        .and_then(uri_name)
                        .map_or_else(|| text("session.attachment.pasted"), SharedString::from),
                    mime_kind(mime_type),
                    Some(*bytes),
                    Delivery::Image,
                    true,
                ),
                PromptBlock::Resource { uri, bytes, .. } if !links.contains(&uri.as_str()) => {
                    let name: SharedString = uri_name(uri).unwrap_or_else(|| uri.clone()).into();
                    let kind = path_kind(&name);
                    (name, kind, Some(*bytes), Delivery::Embedded, false)
                }
                PromptBlock::ResourceLink { uri, name, size, .. } if is_file_uri(uri) => {
                    let name: SharedString = name.clone().into();
                    let kind = path_kind(&name);
                    (name, kind, *size, Delivery::Link, false)
                }
                _ => return None,
            };
            Some(SentAttachment {
                index,
                detail: detail(&kind, bytes, Some(how_said(how))),
                name,
                image,
            })
        })
        .collect()
}

/// Whether `uri` is of a file on this machine: a link to it is an attachment, not an item given.
pub fn is_file_uri(uri: &str) -> bool {
    uri.get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://"))
}

/// "PNG · 240 KB · as an image", what is unknown left out.
fn detail(kind: &str, bytes: Option<u64>, how: Option<SharedString>) -> SharedString {
    let mut parts = vec![kind.to_owned()];
    parts.extend(bytes.map(bytes_said));
    parts.extend(how.map(String::from));
    parts.join(" · ").into()
}

/// How an attachment goes, in a few words.
fn how_said(delivery: Delivery) -> SharedString {
    text(match delivery {
        Delivery::Image => "session.attachment.as_image",
        Delivery::Embedded => "session.attachment.embedded",
        Delivery::Link => "session.attachment.as_link",
    })
}

/// A file's kind, from its name: its extension in capitals ("YAML"), else "File".
fn path_kind(name: &str) -> SharedString {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => extension.to_uppercase().into(),
        _ => text("session.attachment.file"),
    }
}

/// An image's kind, from its MIME type: "PNG", "SVG".
fn mime_kind(mime_type: &str) -> SharedString {
    let essence = mime_type.split(';').next().unwrap_or_default().trim();
    let subtype = essence.split_once('/').map_or(essence, |(_, subtype)| subtype);
    let subtype = subtype.split('+').next().unwrap_or(subtype);
    subtype.to_uppercase().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_said_from_names_and_mime_types() {
        assert_eq!(path_kind("release.yaml").as_ref(), "YAML");
        assert_eq!(path_kind("Makefile").as_ref(), "File");
        assert_eq!(path_kind(".bashrc").as_ref(), "File");
        assert_eq!(mime_kind("image/png").as_ref(), "PNG");
        assert_eq!(mime_kind("image/svg+xml").as_ref(), "SVG");
    }

    fn pending(attachment: Attachment, found: Found) -> Pending {
        Pending {
            id: 1,
            name: "shot.png".into(),
            kind: "PNG".into(),
            preview: None,
            attachment,
            found,
        }
    }

    fn support(image: bool, embedded_context: bool) -> PromptSupport {
        PromptSupport {
            image,
            audio: false,
            embedded_context,
        }
    }

    #[test]
    fn each_chip_says_how_its_attachment_goes_or_why_it_cannot() {
        let image = Attachment::Image {
            data: b"\x89PNG\r\n\x1a\n".as_slice().into(),
            mime_type: "image/png".into(),
        };
        let pasted = pending(
            image,
            Found::Known {
                bytes: 2048,
                image: Some("image/png"),
            },
        );
        assert_eq!(
            pasted.detail(Some(support(true, false))).as_ref(),
            "PNG · 2 KB · as an image"
        );
        assert_eq!(pasted.problem(Some(support(true, false))), None);
        assert_eq!(
            pasted.problem(Some(support(false, true))).as_deref(),
            Some("This agent doesn't take images")
        );
        // Not known yet: nothing said against it, nor how it goes.
        assert_eq!(pasted.problem(None), None);
        assert_eq!(pasted.detail(None).as_ref(), "PNG · 2 KB");

        let notes = Pending {
            name: "notes.md".into(),
            kind: "MD".into(),
            ..pending(
                Attachment::File {
                    path: "/tmp/notes.md".into(),
                },
                Found::Known { bytes: 19, image: None },
            )
        };
        assert_eq!(
            notes.detail(Some(support(false, true))).as_ref(),
            "MD · 19 B · embedded"
        );
        assert_eq!(
            notes.detail(Some(support(false, false))).as_ref(),
            "MD · 19 B · as a link"
        );

        // Too large to embed; a link is not read, so it may go as one.
        let large = Pending {
            found: Found::Known {
                bytes: 3 * MAX_ATTACHMENT_BYTES as u64,
                image: None,
            },
            ..notes.clone()
        };
        assert_eq!(
            large.problem(Some(support(false, true))).as_deref(),
            Some("Too large to send: 24 MB, up to 8 MB")
        );
        assert_eq!(large.problem(Some(support(false, false))), None);

        let folder = Pending {
            found: Found::NotAFile,
            ..notes
        };
        assert_eq!(
            folder.problem(None).as_deref(),
            Some("Only files can be sent, not a folder")
        );
    }

    #[test]
    fn a_file_named_as_an_image_goes_as_one_only_when_its_bytes_are_one() {
        let file = |image| {
            pending(
                Attachment::File {
                    path: "/tmp/shot.png".into(),
                },
                Found::Known { bytes: 2048, image },
            )
        };
        let takes = Some(support(true, false));
        assert_eq!(
            file(Some("image/png")).detail(takes).as_ref(),
            "PNG · 2 KB · as an image"
        );
        assert_eq!(file(None).detail(takes).as_ref(), "PNG · 2 KB · as a link");
    }

    #[test]
    fn the_first_attachment_past_what_a_message_holds_says_so() {
        let shot = |id| Pending {
            id,
            ..pending(
                Attachment::File {
                    path: "/tmp/shot.png".into(),
                },
                Found::Known {
                    bytes: 7 * 1024 * 1024,
                    image: Some("image/png"),
                },
            )
        };
        let attachments = Attachments {
            pending: (0..5).map(shot).collect(),
            ..Attachments::default()
        };
        let problems = attachments.problems(Some(support(true, false)), 10);
        // 3 × 7 MB fit in 24 MB; the fourth does not, and only it says so.
        assert_eq!(problems[..3], [None, None, None]);
        assert_eq!(
            problems[3].as_deref(),
            Some("Too much for one message: 28 MB with what comes before, up to 24 MB")
        );
        assert_eq!(problems[4], None);
        assert!(
            attachments
                .refusal(Some(support(true, false)), 10)
                .is_some_and(|said| said.contains("Too much for one message"))
        );
        // As links, they are not read: nothing to say.
        assert_eq!(attachments.refusal(Some(support(false, false)), 10), None);
    }

    #[test]
    fn a_messages_attachments_are_its_images_embedded_files_and_links_to_files() {
        let page = "https://example.com/acme/widget/pull/1";
        let content = [
            PromptBlock::Text("look".into()),
            PromptBlock::Image {
                mime_type: "image/png".into(),
                uri: None,
                bytes: 2048,
            },
            PromptBlock::ResourceLink {
                uri: page.into(),
                name: "acme/widget#1".into(),
                mime_type: None,
                title: None,
                description: None,
                size: None,
            },
            PromptBlock::Resource {
                uri: page.into(),
                mime_type: Some("text/markdown".into()),
                text: true,
                bytes: 10,
            },
            PromptBlock::Resource {
                uri: "file:///work/my%20notes.md".into(),
                mime_type: Some("text/markdown".into()),
                text: true,
                bytes: 19,
            },
            PromptBlock::ResourceLink {
                uri: "file:///work/build.log".into(),
                name: "build.log".into(),
                mime_type: None,
                title: None,
                description: None,
                size: Some(16),
            },
        ];
        let sent = sent(&content, &[page]);
        let said: Vec<(usize, &str, &str, bool)> = sent
            .iter()
            .map(|sent| (sent.index, sent.name.as_ref(), sent.detail.as_ref(), sent.image))
            .collect();
        assert_eq!(
            said,
            [
                (1, "Pasted image", "PNG · 2 KB · as an image", true),
                (4, "my notes.md", "MD · 19 B · embedded", false),
                (5, "build.log", "LOG · 16 B · as a link", false),
            ]
        );
    }
}
