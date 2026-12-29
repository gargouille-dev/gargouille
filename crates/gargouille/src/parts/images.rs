//! The images of the Markdown the app shows (descriptions, comments, agents' messages): the
//! kit's [`ImageLoader`](gargouille_ui::ImageLoader) on the engine ([`Engine::image`]), which reads them in the background
//! with the right credentials, keeps them and checks them.
//!
//! An image a connection claims as its attachment comes as soon as it is shown; one on another
//! host shows its alt text until the user activates it (a click, Enter), which reads that one
//! ([`ImageOutcome::AskFirst`]: the engine's one policy). Activating any other opens the
//! `preview` over the window, on it, the others shown with it a step away.
//!
//! **Not on the web.** What the user attaches to a message (an image pasted, a file) and what
//! their messages sent (`Origin`) are kept, decoded and previewed the same way; so is a file an
//! agent's text shows (`![alt](file:///…)`), from its session's folders and the temporary one only.
//!
//! **Two steps.** Once read, an image's size is known from its header: enough to lay the text
//! out. Its pixels are decoded only when the kit draws it, on screen or a screen away, off the UI
//! thread, one at a time, and kept at the size it is drawn at (`level`), not its own: a page of
//! 5K screenshots weighs what it shows. Drawn larger later (a wider window, a preview), it is
//! decoded again, the pixels there drawn meanwhile.
//!
//! **What is kept decoded** weighs [`DECODED_BYTES`]. To make room, the images drawn least
//! recently let their pixels go, and are decoded again when next drawn; those drawn since the
//! last one came stay, even past the bound, which what a screen shows does not reach. Room is
//! never why an image fails: what fails is one that can't be read or is too large by itself
//! (`DECODED_STILL`, `DECODED_ANIMATION`), and it says so.
//!
//! [`install`] sets the global when an engine starts, and takes it away before the next one (or
//! when none starts): it holds the engine, which stops only once nothing holds it.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use gargouille_engine::{Engine, Error, IMAGE_RETRY, Image, ImageFormat, ImageOutcome, ImageProblem};
use gargouille_model::ItemKey;
use gargouille_model::agent::{MAX_ATTACHMENT_BYTES, SessionKey};
use gargouille_ui::ImageLoad;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, DevicePixels, EntityId, Global, RenderImage, SharedString, Size, Window,
    size,
};
use image::metadata::Orientation;
use image::{AnimationDecoder as _, ImageDecoder as _};

pub(crate) mod preview;

/// What the images kept decoded may weigh together (bytes), but for those on screen.
pub const DECODED_BYTES: usize = 256 * 1024 * 1024;

/// What a still image may weigh decoded at its own size, at most (bytes): an 8K screenshot is
/// 127 MiB. One is decoded at a time, then kept at the size it is drawn at.
const DECODED_STILL: usize = 128 * 1024 * 1024;

/// What an animation may weigh decoded at its own size, every frame together, at most (bytes).
const DECODED_ANIMATION: usize = 64 * 1024 * 1024;

/// The longest side of an image decoded, in pixels.
const MAX_SIDE: u32 = 16_384;

/// The frames of an animation decoded, at most.
const MAX_FRAMES: usize = 1_000;

/// The app's images, while an engine runs ([`install`]).
#[derive(Debug)]
pub struct Images(pub Arc<AppImages>);

impl Global for Images {}

/// The folders an agent's text may show files from, absolute: its session's, and the system's
/// temporary one.
pub(crate) type Folders = Arc<[PathBuf]>;

/// What an agent's text may show of this machine's files, and whose text it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Files {
    pub(crate) folders: Folders,
    /// The session, and its entry. Each entry's files are read for it: one written again since
    /// an earlier message showed it, or that was not there yet, shows as it is now.
    pub(crate) entry: (SessionKey, i64),
}

/// Where an image comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Origin {
    /// Named by a text about `home`, or about no item: the engine reads it, a connection's
    /// attachment with its token (those of `home` asked first).
    Web { url: SharedString, home: Option<ItemKey> },
    /// Held already: pasted in a composer, or sent with a message.
    Held(Arc<gpui_kit::Image>),
    /// A file the user attached, or an agent says it read or edited.
    File(PathBuf),
    /// A file an agent's text shows, drawn only from the folders `files` says.
    Shown { path: PathBuf, files: Files },
}

impl Origin {
    /// What its slot is kept by: its address on the web, what no address reads as otherwise.
    fn key(&self) -> String {
        match self {
            Self::Web { url, .. } => url.to_string(),
            Self::Held(image) => format!("held:{}", image.id()),
            Self::File(path) => format!("file:{}", path.display()),
            // The folders too: those of a session not read yet refuse files it may show.
            Self::Shown { path, files } => format!("shown:{files:?}:{}", path.display()),
        }
    }
}

/// The size of the image `origin` says, for the view being drawn: `None` until it is here (the
/// view is then drawn again), and for one that can't be had.
pub(crate) fn size_of(origin: &Origin, window: &Window, cx: &mut App) -> Option<Size<DevicePixels>> {
    let images = Arc::clone(&cx.try_global::<Images>()?.0);
    match images.now(origin, window, cx) {
        ImageLoad::Ready(size) => Some(size),
        ImageLoad::Loading(_) | ImageLoad::Waiting(_) | ImageLoad::Failed(_) => None,
    }
}

/// Its pixels, to draw it `size` large in the view being drawn.
pub(crate) fn pixels_of(
    origin: &Origin,
    size: Size<DevicePixels>,
    window: &Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let images = Arc::clone(&cx.try_global::<Images>()?.0);
    images.pixels(origin, size, window, cx)
}

/// Reads the file at `path` again when it is next shown: it changed.
pub(crate) fn file_changed(path: &Path, cx: &mut App) {
    if let Some(images) = cx.try_global::<Images>() {
        let settled = images.0.slots().forget(&Origin::File(path.to_owned()).key());
        settled.apply(cx);
    }
}

/// The connections changed: what could not be had, or waits to be asked for, may be read through one
/// of them now. What is here stays.
pub(crate) fn look_again(cx: &mut App) {
    if let Some(images) = cx.try_global::<Images>() {
        let unread = images.0.slots().connections_changed();
        if unread {
            cx.refresh_windows();
        }
    }
}

/// Sets the global on `engine`, or takes it away (`None`: no engine runs).
pub fn install(engine: Option<Arc<Engine>>, cx: &mut App) {
    match engine {
        Some(engine) => cx.set_global(Images(Arc::new(AppImages::new(engine)))),
        None if cx.has_global::<Images>() => {
            cx.remove_global::<Images>();
        }
        None => {}
    }
}

/// The images asked for, by URL, and the engine that reads them.
pub struct AppImages {
    engine: Arc<Engine>,
    slots: Mutex<Slots>,
    /// Held while an image is decoded: one at a time, so that what they weigh at their own size
    /// never adds up.
    decoding: futures::lock::Mutex<()>,
}

impl std::fmt::Debug for AppImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppImages").finish_non_exhaustive()
    }
}

/// The images by what they are kept by ([`Origin::key`]), and what their pixels weigh.
struct Slots {
    by_url: HashMap<String, Slot>,
    weight: usize,
    /// The images the user asked for: read again without asking, when their pixels are needed
    /// again and the engine no longer has their bytes.
    asked: HashSet<String>,
    /// Bumped as the first image is drawn after pixels came: the window draws every image it
    /// shows in a frame, so one stamped with an earlier epoch is no longer on screen. However
    /// many come between two frames, what the last frame drew keeps the current one.
    epoch: u64,
    /// Pixels came since an image was last drawn.
    came: bool,
    /// Bumped each time an image is drawn: the least recently drawn let go first.
    clock: u64,
    /// What they may weigh together.
    bound: usize,
    /// Bumped as the connections change: what could not be had, asked before, may be now.
    connections: u64,
}

impl Default for Slots {
    fn default() -> Self {
        Self {
            by_url: HashMap::new(),
            weight: 0,
            asked: HashSet::new(),
            epoch: 0,
            came: false,
            clock: 0,
            bound: DECODED_BYTES,
            connections: 0,
        }
    }
}

enum Slot {
    /// Being read: the views to draw again once it has come or failed, and the windows to, when
    /// the user asked for it (before any view drew it loading).
    Reading(Vec<EntityId>, Vec<AnyWindowHandle>, Asked),
    /// Here.
    Here(Here),
    /// It can't be had, and why: not asked again for [`IMAGE_RETRY`], or until the connections change.
    Failed(Instant, ImageProblem, Asked),
    /// On another host than a connection's: its alt text until the user asks for it, or the
    /// connections change.
    AskFirst(Asked),
}

/// Of which connections an image was asked ([`Slots`]'s `connections`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked(u64);

/// An image that was read.
struct Here {
    /// What it is, as its header says.
    read: Read,
    /// Its pixels, while kept.
    pixels: Option<Pixels>,
    /// The views waiting for pixels being decoded, its bytes asked for again.
    decoding: Option<(Vec<EntityId>, Asked)>,
}

/// What reading an image said of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    /// Its own size, in pixels.
    size: (u32, u32),
    /// What it weighs undecoded, in bytes.
    bytes: usize,
}

impl Read {
    fn of(image: &Image) -> Result<Self, ImageProblem> {
        Ok(Self {
            size: measure(image.format, &image.bytes)?,
            bytes: image.bytes.len(),
        })
    }
}

/// An image's pixels, kept.
struct Pixels {
    image: Arc<RenderImage>,
    /// How wide they are.
    width: u32,
    /// When it was last drawn: the epoch, the clock, and the view.
    drawn: (u64, u64, EntityId),
}

/// What a decoded image weighs.
fn weight(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|frame| image.as_bytes(frame).map_or(0, <[u8]>::len))
        .sum()
}

/// How wide an image `own` pixels wide is kept to draw `drawn` pixels wide: its own width halved
/// for as long as it covers what is drawn, as a GPU's mipmaps are. So a window resized does not
/// decode it again at each step, and it is never shrunk by more than half as it is drawn.
fn level(own: u32, drawn: u32) -> u32 {
    let mut width = own;
    while width > 1 && width.div_ceil(2) >= drawn {
        width = width.div_ceil(2);
    }
    width
}

impl Slots {
    /// The image at `url` now, drawn by `view`, and whether it is to be read: `view` then waits
    /// for it.
    fn now(&mut self, url: &str, view: EntityId) -> (ImageLoad, bool) {
        let asked = Asked(self.connections);
        let load = match self.by_url.get_mut(url) {
            Some(Slot::Here(here)) => ImageLoad::Ready(size(side(here.read.size.0), side(here.read.size.1))),
            Some(Slot::Failed(at, problem, of)) if *of == asked && at.elapsed() < IMAGE_RETRY => {
                ImageLoad::Failed(why(*problem))
            }
            Some(Slot::AskFirst(of)) if *of == asked => {
                ImageLoad::Waiting(rust_i18n::t!("image.ask").into_owned().into())
            }
            Some(Slot::Reading(views, ..)) => {
                wait(views, view);
                loading()
            }
            Some(Slot::Failed(..) | Slot::AskFirst(_)) | None => {
                self.by_url
                    .insert(url.to_owned(), Slot::Reading(vec![view], Vec::new(), asked));
                return (loading(), true);
            }
        };
        (load, false)
    }

    /// The pixels kept of the image at `url`, which `view` draws `drawn` pixels wide, and how
    /// wide it is to be decoded, when those are too few (or none): `view` then waits for them.
    fn pixels(&mut self, url: &str, drawn: u32, view: EntityId) -> (Option<Arc<RenderImage>>, Option<u32>) {
        self.clock += 1;
        if std::mem::take(&mut self.came) {
            self.epoch += 1;
        }
        let stamp = (self.epoch, self.clock, view);
        let Some(Slot::Here(here)) = self.by_url.get_mut(url) else {
            return (None, None);
        };
        let wanted = level(here.read.size.0, drawn);
        let kept = here.pixels.as_mut().map(|pixels| {
            pixels.drawn = stamp;
            (Arc::clone(&pixels.image), pixels.width)
        });
        let enough = kept.as_ref().is_some_and(|(_, width)| *width >= wanted);
        let decode = match &mut here.decoding {
            _ if enough => None,
            // Still too few once they come: asked again then, as the view is drawn again.
            Some((views, _)) => {
                wait(views, view);
                None
            }
            None => {
                here.decoding = Some((vec![view], Asked(self.connections)));
                Some(wanted)
            }
        };
        (kept.map(|(image, _)| image), decode)
    }

    /// The user asked for the image at `url`, in `window`: whether it is to be read now (it was
    /// waiting to be asked for).
    fn ask(&mut self, url: &str, window: AnyWindowHandle) -> bool {
        if !matches!(self.by_url.get(url), Some(Slot::AskFirst(_))) {
            return false;
        }
        self.asked.insert(url.to_owned());
        self.by_url.insert(
            url.to_owned(),
            Slot::Reading(Vec::new(), vec![window], Asked(self.connections)),
        );
        true
    }

    /// What the image at `url` weighs undecoded, once it is here.
    fn bytes(&self, url: &str) -> Option<usize> {
        match self.by_url.get(url) {
            Some(Slot::Here(here)) => Some(here.read.bytes),
            _ => None,
        }
    }

    /// Forgets the image at `url`, which may have changed since it was read: what waited for it,
    /// and its pixels, to let go.
    fn forget(&mut self, url: &str) -> Settled {
        match self.by_url.remove(url) {
            Some(Slot::Here(here)) => {
                let mut settled = Settled {
                    views: here.decoding.map_or_default(|(views, _)| views),
                    ..Settled::default()
                };
                if let Some(pixels) = here.pixels {
                    self.weight -= weight(&pixels.image);
                    // What shows them, a preview or another tab, draws again without them.
                    wait(&mut settled.views, pixels.drawn.2);
                    settled.dropped.push(pixels.image);
                }
                settled
            }
            Some(Slot::Reading(views, windows, _)) => Settled {
                views,
                windows,
                dropped: Vec::new(),
            },
            Some(Slot::Failed(..) | Slot::AskFirst(_)) | None => Settled::default(),
        }
    }

    /// The connections changed: what could not be had, or waits to be asked for, is read again when
    /// next drawn, once it was if it is being read. Whether any is such now.
    fn connections_changed(&mut self) -> bool {
        self.connections += 1;
        let unread = |slot: &Slot| matches!(slot, Slot::Failed(..) | Slot::AskFirst(_));
        self.by_url.values().any(unread)
    }

    /// Keeps what reading `url` gave, its size: what waited for it.
    fn settle(&mut self, url: &str, read: &Outcome<Read>) -> Settled {
        // As it was asked: the connections may have changed since, and it is then asked again.
        let asked = match self.by_url.get(url) {
            Some(Slot::Reading(_, _, asked)) => *asked,
            _ => Asked(self.connections),
        };
        let slot = match *read {
            Outcome::Got(read) => Slot::Here(Here {
                read,
                pixels: None,
                decoding: None,
            }),
            Outcome::Failed(problem) => Slot::Failed(Instant::now(), problem, asked),
            Outcome::AskFirst => Slot::AskFirst(asked),
        };
        match self.by_url.insert(url.to_owned(), slot) {
            Some(Slot::Reading(views, windows, _)) => Settled {
                views,
                windows,
                dropped: Vec::new(),
            },
            _ => Settled::default(),
        }
    }

    /// Keeps what `url` is now, read again to be decoded: a file may have changed since, and pixels
    /// are enough or too few by its own size.
    fn reread(&mut self, url: &str, read: Read) {
        if let Some(Slot::Here(here)) = self.by_url.get_mut(url) {
            here.read = read;
        }
    }

    /// Keeps the pixels decoding `url` gave: the views that waited for them, and what was let
    /// go, replaced or to make room (to take off the GPU), its views drawn again in case one
    /// still shows it.
    fn settle_pixels(&mut self, url: &str, decoded: Outcome<Arc<RenderImage>>) -> Settled {
        let mut settled = Settled::default();
        let Some(Slot::Here(here)) = self.by_url.get_mut(url) else {
            return settled;
        };
        let (views, asked) = here
            .decoding
            .take()
            .unwrap_or_else(|| (Vec::new(), Asked(self.connections)));
        settled.views = views;
        let previous = here.pixels.take();
        if let Some(previous) = &previous {
            self.weight -= weight(&previous.image);
            wait(&mut settled.views, previous.drawn.2);
            settled.dropped.push(Arc::clone(&previous.image));
        }
        match decoded {
            Outcome::Got(image) => {
                let (needed, width) = (weight(&image), unsigned(image.size(0).width));
                self.make_room(needed, &mut settled);
                let view = previous
                    .map(|previous| previous.drawn.2)
                    .or_else(|| settled.views.first().copied());
                if let (Some(Slot::Here(here)), Some(view)) = (self.by_url.get_mut(url), view) {
                    self.weight += needed;
                    here.pixels = Some(Pixels {
                        image,
                        width,
                        drawn: (self.epoch, self.clock, view),
                    });
                }
            }
            Outcome::Failed(problem) => {
                self.by_url
                    .insert(url.to_owned(), Slot::Failed(Instant::now(), problem, asked));
            }
            Outcome::AskFirst => {
                self.by_url.insert(url.to_owned(), Slot::AskFirst(asked));
            }
        }
        self.came = true;
        settled
    }

    /// Lets the pixels of the images drawn least recently go until `needed` more fit, or only
    /// those drawn since the last ones came are left.
    fn make_room(&mut self, needed: usize, settled: &mut Settled) {
        if self.weight + needed <= self.bound {
            return;
        }
        let mut candidates: Vec<(u64, String)> = self
            .by_url
            .iter()
            .filter_map(|(url, slot)| match slot {
                Slot::Here(Here { pixels: Some(kept), .. }) if kept.drawn.0 < self.epoch => {
                    Some((kept.drawn.1, url.clone()))
                }
                _ => None,
            })
            .collect();
        candidates.sort();
        for (_, url) in candidates {
            if self.weight + needed <= self.bound {
                break;
            }
            if let Some(Slot::Here(here)) = self.by_url.get_mut(&url)
                && let Some(gone) = here.pixels.take()
            {
                self.weight -= weight(&gone.image);
                wait(&mut settled.views, gone.drawn.2);
                settled.dropped.push(gone.image);
            }
        }
    }
}

/// Adds `view` to those waiting, once.
fn wait(views: &mut Vec<EntityId>, view: EntityId) {
    if !views.contains(&view) {
        views.push(view);
    }
}

/// An image being read.
fn loading() -> ImageLoad {
    ImageLoad::Loading(rust_i18n::t!("image.loading").into_owned().into())
}

/// What the user is told of `problem`.
fn why(problem: ImageProblem) -> SharedString {
    match problem {
        ImageProblem::TooLarge => rust_i18n::t!("image.too_large"),
        ImageProblem::NotDrawn => rust_i18n::t!("image.not_drawn"),
        ImageProblem::Unavailable => rust_i18n::t!("image.unavailable"),
    }
    .into_owned()
    .into()
}

/// A side of an image for the kit: [`MAX_SIDE`] at most.
fn side(pixels: u32) -> DevicePixels {
    i32::try_from(pixels).unwrap_or(i32::MAX).into()
}

/// A side in pixels, none below zero.
fn unsigned(pixels: DevicePixels) -> u32 {
    u32::try_from(i32::from(pixels)).unwrap_or(0)
}

/// What reading an image, or decoding one, gave.
enum Outcome<T> {
    Got(T),
    Failed(ImageProblem),
    AskFirst,
}

impl<T> From<Result<T, ImageProblem>> for Outcome<T> {
    fn from(result: Result<T, ImageProblem>) -> Self {
        result.map_or_else(Self::Failed, Self::Got)
    }
}

/// What settling an image leaves to do.
#[derive(Default)]
struct Settled {
    views: Vec<EntityId>,
    windows: Vec<AnyWindowHandle>,
    dropped: Vec<Arc<RenderImage>>,
}

impl Settled {
    /// Draws again who waited, and takes what was let go off the GPU.
    fn apply(self, cx: &mut App) {
        for view in self.views {
            cx.notify(view);
        }
        for window in self.windows {
            let _ = window.update(cx, |_, window, _| window.refresh());
        }
        for image in self.dropped {
            cx.drop_image(image, None);
        }
    }
}

impl AppImages {
    fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            slots: Mutex::default(),
            decoding: futures::lock::Mutex::default(),
        }
    }

    /// How many images have their pixels kept, and what those weigh together, in bytes.
    #[must_use]
    pub fn decoded(&self) -> (usize, usize) {
        let slots = self.slots();
        let kept = |slot: &&Slot| matches!(slot, Slot::Here(Here { pixels: Some(_), .. }));
        (slots.by_url.values().filter(kept).count(), slots.weight)
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The image `origin` says, undecoded: the engine's for one on the web, as asked for by the
    /// user if they ever did. To await off the UI thread.
    fn bytes(&self, origin: &Origin) -> impl Future<Output = Outcome<Image>> + Send + use<> {
        let reading = match origin {
            Origin::Web { url, home } => {
                let asked = self.slots().asked.contains(url.as_ref());
                Ok(self.engine.image(url.to_string(), home.clone(), asked))
            }
            Origin::Held(_) | Origin::File(_) | Origin::Shown { .. } => Err(origin.clone()),
        };
        async move {
            match reading {
                Ok(reading) => outcome(reading.await),
                Err(Origin::Held(image)) => held(&image.bytes).into(),
                Err(Origin::File(path)) => file(&path).into(),
                Err(Origin::Shown { path, files }) => shown(&path, &files.folders).into(),
                Err(Origin::Web { .. }) => Outcome::Failed(ImageProblem::Unavailable),
            }
        }
    }

    /// The image `origin` says now, for the view being drawn: read if it was not, the view drawn
    /// again once it has come.
    fn now(self: &Arc<Self>, origin: &Origin, window: &Window, cx: &mut App) -> ImageLoad {
        let (load, read) = self.slots().now(&origin.key(), window.current_view());
        if read {
            self.read(origin.clone(), cx);
        }
        load
    }

    /// Its pixels, to draw it `size` large in the view being drawn: decoded if those kept are too
    /// few, the view drawn again once they are.
    fn pixels(
        self: &Arc<Self>,
        origin: &Origin,
        size: Size<DevicePixels>,
        window: &Window,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let (pixels, decode) = self
            .slots()
            .pixels(&origin.key(), unsigned(size.width), window.current_view());
        if let Some(width) = decode {
            self.decode(origin.clone(), width, cx);
        }
        pixels
    }

    /// The user asked for the image `origin` says, in `window`: read, if it was waiting to be
    /// asked for. Whether it was.
    fn ask(self: &Arc<Self>, origin: &Origin, window: &Window, cx: &mut App) -> bool {
        let asked = self.slots().ask(&origin.key(), window.window_handle());
        if asked {
            self.read(origin.clone(), cx);
        }
        asked
    }

    /// Reads the image `origin` says in the background, for its size, then draws again who waited.
    fn read(self: &Arc<Self>, origin: Origin, cx: &mut App) {
        let reading = self.bytes(&origin);
        let images = Arc::clone(self);
        #[allow(clippy::disallowed_methods, reason = "one-shot read; it settles its slot either way")]
        cx.spawn(async move |cx| {
            let read = cx
                .background_spawn(async move {
                    match reading.await {
                        Outcome::Got(image) => Read::of(&image).into(),
                        Outcome::Failed(problem) => Outcome::Failed(problem),
                        Outcome::AskFirst => Outcome::AskFirst,
                    }
                })
                .await;
            let settled = images.slots().settle(&origin.key(), &read);
            cx.update(|cx| settled.apply(cx));
        })
        .detach();
    }

    /// Decodes the image `origin` says, which was read, off the UI thread, `width` pixels wide,
    /// then draws again who waited. Its bytes are read again: the engine keeps those of the web,
    /// in memory or on disk.
    fn decode(self: &Arc<Self>, origin: Origin, width: u32, cx: &mut App) {
        let reading = self.bytes(&origin);
        let images = Arc::clone(self);
        #[allow(
            clippy::disallowed_methods,
            reason = "one-shot decode; it settles its slot either way"
        )]
        cx.spawn(async move |cx| {
            let alone = Arc::clone(&images);
            let (read, decoded) = cx
                .background_spawn(async move {
                    match reading.await {
                        Outcome::Got(image) => {
                            let _guard = alone.decoding.lock().await;
                            let read = Read::of(&image).ok();
                            let decoded = decode(image.format, &image.bytes, width)
                                .map(|frames| Arc::new(RenderImage::new(frames)));
                            (read, decoded.into())
                        }
                        Outcome::Failed(problem) => (None, Outcome::Failed(problem)),
                        Outcome::AskFirst => (None, Outcome::AskFirst),
                    }
                })
                .await;
            let settled = {
                let mut slots = images.slots();
                if let Some(read) = read {
                    slots.reread(&origin.key(), read);
                }
                slots.settle_pixels(&origin.key(), decoded)
            };
            cx.update(|cx| settled.apply(cx));
        })
        .detach();
    }
}

/// An image held: what its first bytes say it is.
fn held(bytes: &[u8]) -> Result<Image, ImageProblem> {
    let format = ImageFormat::of(bytes).ok_or(ImageProblem::NotDrawn)?;
    Ok(Image {
        format,
        bytes: bytes.into(),
    })
}

/// The image in the file at `path`: a regular one, no larger than what may be attached.
fn file(path: &Path) -> Result<Image, ImageProblem> {
    let unavailable = |_| ImageProblem::Unavailable;
    // Not opened when it is no file: opening a named pipe waits.
    if !std::fs::metadata(path).map_err(unavailable)?.is_file() {
        return Err(ImageProblem::NotDrawn);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(unavailable)?
        .take(MAX_ATTACHMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(ImageProblem::TooLarge);
    }
    held(&bytes)
}

/// The image in the file at `path`, if it is in one of `folders` once links are followed.
fn shown(path: &Path, folders: &[PathBuf]) -> Result<Image, ImageProblem> {
    let path = path.canonicalize().map_err(|_| ImageProblem::Unavailable)?;
    let within = folders
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .any(|folder| path.starts_with(folder));
    if !within {
        return Err(ImageProblem::Unavailable);
    }
    file(&path)
}

/// What the engine's answer gives.
fn outcome(read: Result<ImageOutcome, Error>) -> Outcome<Image> {
    match read {
        Ok(ImageOutcome::Image(image)) => Outcome::Got(image),
        Ok(ImageOutcome::AskFirst) => Outcome::AskFirst,
        Err(Error::Image { problem, .. }) => Outcome::Failed(problem),
        Err(_) => Outcome::Failed(ImageProblem::Unavailable),
    }
}

/// The bounds of a decoder: [`MAX_SIDE`], and `weight` allocated at most.
fn limits(weight: usize) -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(weight as u64);
    limits
}

/// Why a decoder refused an image.
#[expect(clippy::needless_pass_by_value, reason = "given to `map_err`")]
fn refused(error: image::ImageError) -> ImageProblem {
    match error {
        image::ImageError::Limits(_) => ImageProblem::TooLarge,
        _ => ImageProblem::NotDrawn,
    }
}

/// A still image's decoder.
fn still_decoder(format: image::ImageFormat, bytes: &[u8]) -> Result<impl image::ImageDecoder + '_, ImageProblem> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits(DECODED_STILL));
    reader.into_decoder().map_err(refused)
}

fn gif_decoder(bytes: &[u8]) -> Result<image::codecs::gif::GifDecoder<Cursor<&[u8]>>, ImageProblem> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).map_err(refused)?;
    decoder.set_limits(limits(DECODED_ANIMATION)).map_err(refused)?;
    Ok(decoder)
}

fn webp_decoder(bytes: &[u8]) -> Result<image::codecs::webp::WebPDecoder<Cursor<&[u8]>>, ImageProblem> {
    let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).map_err(refused)?;
    let weight = if decoder.has_animation() {
        DECODED_ANIMATION
    } else {
        DECODED_STILL
    };
    decoder.set_limits(limits(weight)).map_err(refused)?;
    Ok(decoder)
}

/// The size an image of `format` draws at, its orientation applied, from its header alone;
/// refused when it is too large to decode.
fn measure(format: ImageFormat, bytes: &[u8]) -> Result<(u32, u32), ImageProblem> {
    match format {
        ImageFormat::Png => measure_still(still_decoder(image::ImageFormat::Png, bytes)?),
        ImageFormat::Jpeg => measure_still(still_decoder(image::ImageFormat::Jpeg, bytes)?),
        ImageFormat::Gif => {
            let size = gif_decoder(bytes)?.dimensions();
            frame_weight(size, DECODED_ANIMATION).map(|_| size)
        }
        ImageFormat::Webp => {
            let decoder = webp_decoder(bytes)?;
            if decoder.has_animation() {
                let size = decoder.dimensions();
                frame_weight(size, DECODED_ANIMATION).map(|_| size)
            } else {
                measure_still(decoder)
            }
        }
    }
}

fn measure_still(mut decoder: impl image::ImageDecoder) -> Result<(u32, u32), ImageProblem> {
    let (width, height) = decoder.dimensions();
    frame_weight((width, height), DECODED_STILL)?;
    Ok(match decoder.orientation().map_err(refused)? {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => {
            (height, width)
        }
        _ => (width, height),
    })
}

/// Decodes an image of `format`, shrunk to `width` pixels wide when wider: its frames, in the
/// GPU's order (BGRA). Refused before it is decoded when its size says it is too large, and as
/// soon as an animation's frames together go past [`DECODED_ANIMATION`] or [`MAX_FRAMES`].
fn decode(format: ImageFormat, bytes: &[u8], width: u32) -> Result<Vec<image::Frame>, ImageProblem> {
    match format {
        ImageFormat::Png => still(still_decoder(image::ImageFormat::Png, bytes)?, width),
        ImageFormat::Jpeg => still(still_decoder(image::ImageFormat::Jpeg, bytes)?, width),
        ImageFormat::Gif => {
            let decoder = gif_decoder(bytes)?;
            let canvas = frame_weight(decoder.dimensions(), DECODED_ANIMATION)?;
            frames(decoder.into_frames(), canvas, width)
        }
        ImageFormat::Webp => {
            let mut decoder = webp_decoder(bytes)?;
            if decoder.has_animation() {
                let _ = decoder.set_background_color(image::Rgba([0, 0, 0, 0]));
                let canvas = frame_weight(decoder.dimensions(), DECODED_ANIMATION)?;
                frames(decoder.into_frames(), canvas, width)
            } else {
                still(decoder, width)
            }
        }
    }
}

/// What one frame of `size` weighs decoded (RGBA); refused past `most`.
fn frame_weight((width, height): (u32, u32), most: usize) -> Result<usize, ImageProblem> {
    let weight = usize::try_from(u64::from(width) * u64::from(height) * 4).map_err(|_| ImageProblem::TooLarge)?;
    if weight == 0 {
        return Err(ImageProblem::NotDrawn);
    }
    if weight > most || width > MAX_SIDE || height > MAX_SIDE {
        return Err(ImageProblem::TooLarge);
    }
    Ok(weight)
}

/// A still image's one frame, its orientation applied, `width` pixels wide at most.
fn still(mut decoder: impl image::ImageDecoder, width: u32) -> Result<Vec<image::Frame>, ImageProblem> {
    frame_weight(decoder.dimensions(), DECODED_STILL)?;
    let orientation = decoder.orientation().map_err(refused)?;
    let mut still = image::DynamicImage::from_decoder(decoder).map_err(refused)?;
    still.apply_orientation(orientation);
    let mut pixels = shrunk(still.into_rgba8(), width);
    to_bgra(&mut pixels);
    Ok(vec![image::Frame::new(pixels)])
}

/// An animation's frames, each `canvas` bytes decoded, `width` pixels wide at most: refused as
/// soon as the next would go past [`DECODED_ANIMATION`] or [`MAX_FRAMES`].
fn frames(decoded: image::Frames<'_>, canvas: usize, width: u32) -> Result<Vec<image::Frame>, ImageProblem> {
    let mut frames = Vec::new();
    for frame in decoded {
        if frames.len() >= MAX_FRAMES || (frames.len() + 1).saturating_mul(canvas) > DECODED_ANIMATION {
            return Err(ImageProblem::TooLarge);
        }
        let frame = frame.map_err(refused)?;
        let delay = frame.delay();
        let mut pixels = shrunk(frame.into_buffer(), width);
        to_bgra(&mut pixels);
        frames.push(image::Frame::from_parts(pixels, 0, 0, delay));
    }
    if frames.is_empty() {
        return Err(ImageProblem::NotDrawn);
    }
    Ok(frames)
}

/// `pixels` shrunk to `width` when wider, its aspect kept.
fn shrunk(mut pixels: image::RgbaImage, width: u32) -> image::RgbaImage {
    let (own, tall) = pixels.dimensions();
    if own <= width {
        return pixels;
    }
    let height = (u64::from(tall) * u64::from(width)).div_ceil(u64::from(own));
    let height = u32::try_from(height).unwrap_or(tall);
    // Averaged by how much each pixel shows, so what is transparent lends no colour to an edge.
    let clear = pixels.pixels().any(|pixel| pixel[3] != u8::MAX);
    if clear {
        for pixel in pixels.pixels_mut() {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel.0[..3] {
                *channel = u8::try_from(u16::from(*channel) * alpha / 255).unwrap_or(u8::MAX);
            }
        }
    }
    let mut small = image::imageops::resize(&pixels, width, height, image::imageops::FilterType::Triangle);
    if clear {
        for pixel in small.pixels_mut() {
            let alpha = u16::from(pixel[3]).max(1);
            for channel in &mut pixel.0[..3] {
                *channel = u8::try_from(u16::from(*channel) * 255 / alpha).unwrap_or(u8::MAX);
            }
        }
    }
    small
}

/// RGBA to the GPU's BGRA.
fn to_bgra(pixels: &mut image::RgbaImage) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

#[cfg(test)]
mod tests;
