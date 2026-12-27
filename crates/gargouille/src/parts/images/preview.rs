//! The images shown together (an item's description and comments, a message, what a composer has
//! attached), opened large over the window in the kit's [`ImagePreview`](gargouille_ui::ImagePreview):
//! the one activated first, the others a step away, in the order they are read.
//!
//! They are the app's own ([`super`]): drawn from the same slots, so nothing is read or decoded
//! twice, and one on another host is read only once the user asks for that one, with the
//! preview's button. Seeing it wait there, or its thumbnail, asks nothing.
//!
//! What the preview holds names images, never the engine: it is looked up as they are drawn, so an
//! open preview keeps no engine from stopping.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gargouille_engine::{Image, ImageFormat, ImageProblem};
use gargouille_model::ItemKey;
use gargouille_model::agent::{file_path, is_file_uri, uri_name};
use gargouille_ui::{
    AlertVariant, ImageLoad, ImageLoader, ImagePreviewLabels, ImagesFrom, Markdown, Notification, PreviewImage,
    TextImage, open_image_preview, push_notification,
};
use gpui_kit::{App, ClipboardItem, DevicePixels, RenderImage, SharedString, SharedUri, Size, Window};

use super::{AppImages, Folders, Images, Origin, Outcome, loading, why};
use crate::common::words::{bytes_said, text};

/// What shows images: a text, or an image on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shows {
    /// A text in Markdown, as it is drawn, about `home`, or about no item. It may show files of
    /// this machine from `files` only: `None` for any text but an agent's.
    Text {
        text: SharedString,
        home: Option<ItemKey>,
        files: Option<Folders>,
    },
    /// An image attached to a message, its name.
    Image { name: SharedString, origin: Origin },
}

/// The images shown together, in the order they are read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gallery(Arc<[Shows]>);

/// An image of a [`Gallery`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    name: SharedString,
    origin: Origin,
}

impl Gallery {
    pub(crate) fn new(shows: impl IntoIterator<Item = Shows>) -> Self {
        Self(shows.into_iter().collect())
    }

    /// The loader of the images of its text `at`, for its [`Markdown`]: activating one opens it
    /// among all. `None` when no engine runs.
    pub(crate) fn loader(&self, at: usize, cx: &App) -> Option<Arc<dyn ImageLoader>> {
        let images = Arc::clone(&cx.try_global::<Images>()?.0);
        let (home, files) = match self.0.get(at)? {
            Shows::Text { home, files, .. } => (home.clone(), files.clone()),
            Shows::Image { .. } => return None,
        };
        Some(Arc::new(Loader {
            images,
            home,
            files,
            gallery: self.clone(),
            at,
        }))
    }

    /// Opens the preview on the image `place` of what shows `at`.
    pub(crate) fn open(&self, at: usize, place: usize, window: &mut Window, cx: &mut App) {
        let (shown, start) = self.images(at, place);
        for image in &shown {
            // A file may have changed since it was last shown.
            if let (Origin::File(_) | Origin::Shown { .. }, Some(images)) = (&image.origin, images(cx)) {
                let settled = images.slots().forget(&image.origin.key());
                settled.apply(cx);
            }
        }
        let shown = shown.into_iter().map(previewed).collect();
        open_image_preview(window, cx, shown, start, labels());
    }

    /// Its images, and which of them is the image `place` of what shows `at`.
    fn images(&self, at: usize, place: usize) -> (Vec<Shown>, usize) {
        let mut shown = Vec::new();
        let mut start = 0;
        for (index, shows) in self.0.iter().enumerate() {
            if index == at {
                start = shown.len() + place;
            }
            match shows {
                Shows::Text { text, home, files } => {
                    shown.extend(
                        Markdown::images_in(text, from(files.as_ref()))
                            .into_iter()
                            .map(|image| Shown {
                                name: name_of(&image),
                                origin: origin(&image.url, home.as_ref(), files.as_ref()),
                            }),
                    );
                }
                Shows::Image { name, origin } => shown.push(Shown {
                    name: name.clone(),
                    origin: origin.clone(),
                }),
            }
        }
        (shown, start)
    }
}

/// Where the images of a text that may show `files` are.
fn from(files: Option<&Folders>) -> ImagesFrom {
    match files {
        Some(_) => ImagesFrom::WebAndFiles,
        None => ImagesFrom::Web,
    }
}

/// The image at `url` in a text about `home`, which may show `files`.
fn origin(url: &SharedUri, home: Option<&ItemKey>, files: Option<&Folders>) -> Origin {
    match files {
        // One that names no file here (`/tmp/a.png` on Windows) can't be read: never asked of the web.
        Some(folders) if is_file_uri(url) => Origin::Shown {
            path: file_path(url).unwrap_or_default(),
            folders: Arc::clone(folders),
        },
        _ => Origin::Web {
            url: url.to_string().into(),
            home: home.cloned(),
        },
    }
}

/// The files `text`, an agent's that may show those of `folders`, shows, in order.
pub(crate) fn files_in(text: &str, folders: &Folders) -> Vec<Origin> {
    // Asked of each message as it is written: most show none, and need no parse.
    if !text.to_ascii_lowercase().contains("file:///") {
        return Vec::new();
    }
    Markdown::images_in(text, ImagesFrom::WebAndFiles)
        .iter()
        .map(|image| origin(&image.url, None, Some(folders)))
        .filter(|origin| matches!(origin, Origin::Shown { .. }))
        .collect()
}

/// What an image of a text is called: its alt text, else its file's name, else its host. Never
/// its whole address.
fn name_of(image: &TextImage) -> SharedString {
    if let Some(alt) = &image.alt {
        return alt.clone();
    }
    if let Some(name) = file_path(&image.url).as_deref().and_then(Path::file_name) {
        return name.to_string_lossy().into_owned().into();
    }
    let (host, path) = host_and_path(&image.url);
    // An attachment's address may end in an id: only what has an extension is a file's name.
    match uri_name(path).filter(|name| name.contains('.')) {
        Some(name) => name.into(),
        None => host.to_owned().into(),
    }
}

/// The host of `url`, and what follows it.
fn host_and_path(url: &str) -> (&str, &str) {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    (authority.rsplit_once('@').map_or(authority, |(_, host)| host), path)
}

/// The app's images now, while an engine runs.
fn images(cx: &App) -> Option<Arc<AppImages>> {
    cx.try_global::<Images>().map(|images| Arc::clone(&images.0))
}

/// `shown` for the kit's preview.
fn previewed(shown: Shown) -> PreviewImage {
    let Shown { name, origin } = shown;
    let (load, pixels, detail, ask, copied) = (
        origin.clone(),
        origin.clone(),
        origin.key(),
        origin.clone(),
        origin.clone(),
    );
    let (saved, saved_as) = (origin.clone(), name.clone());
    let image = PreviewImage::new(
        name,
        move |window, cx| match images(cx).map(|images| images.now(&load, window, cx)) {
            // The button under these words is what loads it.
            Some(ImageLoad::Waiting(_)) => ImageLoad::Waiting(text("image.preview.elsewhere")),
            Some(load) => load,
            // The engine starts again: its images come back with it.
            None => loading(),
        },
        move |size, window, cx| images(cx)?.pixels(&pixels, size, window, cx),
    )
    .detail(move |cx| {
        let bytes = images(cx)?.slots().bytes(&detail)?;
        Some(bytes_said(bytes as u64).into())
    })
    .on_ask(move |window, cx| {
        if let Some(images) = images(cx) {
            images.ask(&ask, window, cx);
        }
    })
    .on_copy(move |window, cx| copy(&copied, window, cx))
    .on_save(move |window, cx| save(&saved, saved_as.clone(), window, cx));
    match origin {
        Origin::Web { url, .. } => image.on_browser(move |_, cx| cx.open_url(&url)),
        Origin::Held(_) | Origin::File(_) | Origin::Shown { .. } => image,
    }
}

/// Puts the image `origin` says on the clipboard, as it was served.
fn copy(origin: &Origin, window: &mut Window, cx: &mut App) {
    let Some(images) = images(cx) else { return };
    let reading = images.bytes(origin);
    #[allow(clippy::disallowed_methods, reason = "one-shot copy; only a failure is told")]
    window
        .spawn(cx, async move |cx| {
            let read = cx.background_executor().spawn(reading).await;
            let _ = cx.update(|window, cx| match got(read) {
                Ok(image) => cx.write_to_clipboard(ClipboardItem::new_image(&gpui_kit::Image::from_bytes(
                    clipboard_format(image.format),
                    image.bytes.to_vec(),
                ))),
                Err(problem) => failed("image.preview.not_copied", &why(problem), window, cx),
            });
        })
        .detach();
}

/// Asks where to save the image `origin` says, called `name`, then writes it there as it was
/// served.
fn save(origin: &Origin, name: SharedString, window: &mut Window, cx: &mut App) {
    let Some(images) = images(cx) else { return };
    let reading = images.bytes(origin);
    #[allow(clippy::disallowed_methods, reason = "one-shot save; only a failure is told")]
    window
        .spawn(cx, async move |cx| {
            let saved = async {
                let image =
                    got(cx.background_executor().spawn(reading).await).map_err(|problem| why(problem).to_string())?;
                let suggested = file_name(&name, image.format);
                let chosen = cx
                    .update(|_, cx| cx.prompt_for_new_path(&folder(), Some(&suggested)))
                    .map_err(|error| error.to_string())?;
                let path = match chosen.await {
                    Ok(Ok(Some(path))) => path,
                    // Dismissed.
                    Ok(Ok(None)) | Err(_) => return Ok(()),
                    Ok(Err(error)) => return Err(error.to_string()),
                };
                cx.background_executor()
                    .spawn(async move { std::fs::write(path, &image.bytes) })
                    .await
                    .map_err(|error| error.to_string())
            }
            .await;
            if let Err(why) = saved {
                let _ = cx.update(|window, cx| failed("image.preview.not_saved", &why, window, cx));
            }
        })
        .detach();
}

/// The image read, or why it can't be had: one waiting to be asked for was let go meanwhile.
fn got(read: Outcome<Image>) -> Result<Image, ImageProblem> {
    match read {
        Outcome::Got(image) => Ok(image),
        Outcome::Failed(problem) => Err(problem),
        Outcome::AskFirst => Err(ImageProblem::Unavailable),
    }
}

/// Tells the user what `key` says failed, and `why`.
fn failed(key: &str, why: &str, window: &mut Window, cx: &mut App) {
    let said = rust_i18n::t!(key, why = why).into_owned();
    push_notification(window, cx, Notification::new(AlertVariant::Destructive, said));
}

/// Where the file chooser opens: the user's downloads, else their home.
fn folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

/// The longest name suggested for a file, in characters, its extension apart.
const NAME_CHARS: usize = 100;

/// The name suggested for the file of an image called `name`: what no file system takes left out,
/// with the extension of its `format`.
fn file_name(name: &str, format: ImageFormat) -> String {
    let extensions: &[&str] = match format {
        ImageFormat::Png => &["png"],
        ImageFormat::Jpeg => &["jpg", "jpeg"],
        ImageFormat::Gif => &["gif"],
        ImageFormat::Webp => &["webp"],
    };
    let name: String = name
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                character
            }
        })
        .collect();
    let name = name.trim_matches(|character: char| character == '.' || character.is_whitespace());
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if extensions.iter().any(|known| extension.eq_ignore_ascii_case(known)) => {
            (stem, extension)
        }
        _ => (name, extensions[0]),
    };
    let stem: String = stem.chars().take(NAME_CHARS).collect();
    let stem = if stem.is_empty() { "image" } else { &stem };
    format!("{stem}.{extension}")
}

fn clipboard_format(format: ImageFormat) -> gpui_kit::ImageFormat {
    match format {
        ImageFormat::Png => gpui_kit::ImageFormat::Png,
        ImageFormat::Jpeg => gpui_kit::ImageFormat::Jpeg,
        ImageFormat::Gif => gpui_kit::ImageFormat::Gif,
        ImageFormat::Webp => gpui_kit::ImageFormat::Webp,
    }
}

/// The preview's words.
fn labels() -> ImagePreviewLabels {
    ImagePreviewLabels {
        zoom: Rc::new(|percent| {
            rust_i18n::t!("image.preview.zoom", percent = percent)
                .into_owned()
                .into()
        }),
        zoom_out: text("image.preview.zoom_out"),
        zoom_in: text("image.preview.zoom_in"),
        actual_size: text("image.preview.actual_size"),
        fit: text("image.preview.fit"),
        place: Rc::new(|at, count| {
            rust_i18n::t!("image.preview.place", at = at, count = count)
                .into_owned()
                .into()
        }),
        previous: text("image.preview.previous"),
        next: text("image.preview.next"),
        images: text("image.preview.images"),
        copy: text("image.preview.copy"),
        save: text("image.preview.save"),
        browser: text("image.preview.browser"),
        close: text("image.preview.close"),
        load: text("image.preview.load"),
    }
}

/// The loader of one text's images: the app's, opened among those shown with them.
struct Loader {
    images: Arc<AppImages>,
    home: Option<ItemKey>,
    files: Option<Folders>,
    gallery: Gallery,
    at: usize,
}

impl Loader {
    fn origin(&self, url: &SharedUri) -> Origin {
        origin(url, self.home.as_ref(), self.files.as_ref())
    }
}

impl ImageLoader for Loader {
    fn from(&self) -> ImagesFrom {
        from(self.files.as_ref())
    }

    fn image(&self, url: &SharedUri, window: &mut Window, cx: &mut App) -> ImageLoad {
        self.images.now(&self.origin(url), window, cx)
    }

    fn pixels(
        &self,
        url: &SharedUri,
        size: Size<DevicePixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        self.images.pixels(&self.origin(url), size, window, cx)
    }

    /// One waiting to be asked for is read, in place; any other opens in the preview.
    fn open(&self, url: &SharedUri, place: usize, window: &mut Window, cx: &mut App) {
        if !self.images.ask(&self.origin(url), window, cx) {
            self.gallery.open(self.at, place, window, cx);
        }
    }
}

#[cfg(test)]
mod tests;
