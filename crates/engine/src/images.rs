//! The images in the text the app shows (a description's, a comment's, an agent's message), read
//! in the background for the app's Markdown (#908), never on the UI thread.
//!
//! **Which are read unasked** ([`reads_unasked`], the one policy). A file a user attached on a
//! forge (an image dropped in a GitHub issue, a GitLab upload) is read as soon as it is shown,
//! through the connection whose attachment it is ([`Connector::attachment`]). An image on any
//! other host is read only once the user asks for it (activates it): text anyone or an agent
//! writes would otherwise make the app send a request where its author chooses, as soon as it is
//! drawn, a tracking pixel or, in an agent's text, a channel out for what it read (#942). One
//! asked for once is shown from the cache after.
//!
//! **Whose credentials.** An attachment goes with its connection's token, which each source kind
//! sends to its own host only. Anything else goes through the shared client ([`Fetch`]) without
//! credentials, cookies or a referrer, never to this machine or a private network. A redirect
//! away from a host (a signed URL on a storage host) is followed without credentials too,
//! [`MAX_REDIRECTS`] at most. HTTPS only.
//!
//! **What is taken.** [`MAX_IMAGE`] at most (refused while it is read), an answer whose
//! `Content-Type` says an image (or says nothing more than bytes), and whose content is a PNG,
//! JPEG, GIF or WebP: the format comes from the bytes, never from the header. SVG is refused,
//! whatever it is served as: it is a document (scripts, external references, fonts, unbounded
//! drawing work), not pixels, and a badge drawn as SVG shows as its alt text. How large it is
//! decoded is the app's to bound, as it decodes it off its UI thread.
//!
//! **What is kept.** In memory, [`MEMORY_BYTES`] at most (the least recently asked go first), and
//! on disk in the cache directory, [`MAX_BYTES`] at most (the least recently used go first). An
//! attachment is kept under its connection (one removed takes its attachments with it at the next
//! start, [`Images::tidy`]) for as long as there is room; any other image for
//! [`OTHER_FRESH_FOR`], then read again when asked. What failed is not asked again for
//! [`IMAGE_RETRY`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use gargouille_model::Timestamp;
use gargouille_source::Connector;
use gargouille_source::http::{Fetch, Request, Response};
use sha2::{Digest as _, Sha256};

use crate::failures::{Asking, Failures};

/// What one image may weigh, at most (bytes): GitHub's own limit for an attached image.
pub const MAX_IMAGE: usize = 10 * 1024 * 1024;

/// What the images kept on disk may weigh together, at most.
pub(crate) const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// What the images kept in memory may weigh together, at most.
pub(crate) const MEMORY_BYTES: usize = 64 * 1024 * 1024;

/// How long an image that could not be had waits before it is asked again: the app's own
/// loader waits as long before asking again.
pub const IMAGE_RETRY: Duration = Duration::from_mins(5);

/// How long an image no connection claims is shown from the cache before it is read again
/// (once asked): a badge, a chart change; an attachment does not.
pub(crate) const OTHER_FRESH_FOR: i64 = 24 * 60 * 60 * 1000;

/// [`IMAGE_RETRY`], in milliseconds.
pub(crate) fn retry_after() -> i64 {
    i64::try_from(IMAGE_RETRY.as_millis()).unwrap_or(i64::MAX)
}

/// How long reading one image (each hop) may take.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Redirects followed off a host, at most.
pub(crate) const MAX_REDIRECTS: usize = 5;

/// How many images are read at the same time, at most.
const AT_ONCE: usize = 4;

/// An image file's extension.
const EXTENSION: &str = ".image";

/// A file being written: its name, then this.
const PARTIAL: &str = ".partial";

/// How long a file being written may stay: one older was left by a write that never ended.
const PARTIAL_LEFT_AFTER: Duration = Duration::from_mins(1);

/// What an image file starts with: its format's version, then when it was read (milliseconds,
/// little-endian), then the image.
const HEADER: &[u8; 8] = b"GIMAGE1\n";

/// Whether an image is read without the user asking for it: when a connection claims it as its
/// attachment, and only then (#942). The one place this is decided; a setting would be read
/// here.
pub(crate) fn reads_unasked(claimed: bool) -> bool {
    claimed
}

/// What an image is, by its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF, maybe animated.
    Gif,
    /// WebP, maybe animated.
    Webp,
}

impl ImageFormat {
    /// The format of `bytes`, by their first bytes; `None` when they are none the app draws.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }
}

/// An image read: its format and its bytes, undecoded.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    /// What it is.
    pub format: ImageFormat,
    /// Its bytes, as served.
    pub bytes: Arc<[u8]>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("format", &self.format)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// What asking for an image gives ([`Engine::image`](crate::Engine::image)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageOutcome {
    /// Here.
    Image(Image),
    /// Not read: no connection claims it, and the user did not ask for it (the one policy).
    /// Its alt text shows until they do.
    AskFirst,
}

/// What kind of problem keeps an image from showing: what the user is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageProblem {
    /// It is larger than the app takes ([`MAX_IMAGE`]).
    TooLarge,
    /// It is no image, or none the app draws (an SVG).
    NotDrawn,
    /// It could not be read: not found, not allowed, no network.
    Unavailable,
}

/// Why an image can't be had: its kind, and words for the log that name neither its URL nor a
/// credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(crate) problem: ImageProblem,
    pub(crate) why: String,
}

impl Refused {
    /// It could not be read.
    fn new(why: impl Into<String>) -> Self {
        Self {
            problem: ImageProblem::Unavailable,
            why: why.into(),
        }
    }

    /// It is none the app draws.
    fn not_drawn(why: impl Into<String>) -> Self {
        Self {
            problem: ImageProblem::NotDrawn,
            why: why.into(),
        }
    }
}

/// Who waits for an image another read reads.
type Waiter = futures::channel::oneshot::Sender<Result<ImageOutcome, Refused>>;

/// An image kept: its bytes, when it was read, and whether it is an attachment.
#[derive(Debug, Clone)]
struct Kept {
    image: Image,
    read_at: Timestamp,
    attachment: bool,
}

impl Kept {
    /// Whether it may be shown at `now`: an attachment always, any other image for
    /// [`OTHER_FRESH_FOR`].
    fn fresh(&self, now: Timestamp) -> bool {
        self.attachment || now.0.saturating_sub(self.read_at.0) < OTHER_FRESH_FOR
    }
}

/// The images kept, in memory and on disk, and what is being read.
pub(crate) struct Images {
    dir: PathBuf,
    /// How an image no connection serves as its attachment is reached: without credentials.
    fetch: Arc<dyn Fetch>,
    max_bytes: u64,
    memory_bytes: usize,
    memory: Mutex<Memory>,
    /// The images that could not be had, and of what, by key ([`key`]).
    failed: Mutex<Failures<ImageProblem>>,
    /// The images being read, by key and what they are asked of, with who waits for each besides its
    /// reader: once the connections changed, a read from before is not waited for.
    reading: Mutex<HashMap<(String, Asking), Vec<Waiter>>>,
    permits: tokio::sync::Semaphore,
}

impl std::fmt::Debug for Images {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Images").field("dir", &self.dir).finish_non_exhaustive()
    }
}

/// The images kept in memory, by key, each with when it was last asked for.
#[derive(Debug, Default)]
struct Memory {
    images: HashMap<String, (Kept, u64)>,
    weight: usize,
    clock: u64,
}

impl Memory {
    fn get(&mut self, key: &str) -> Option<Kept> {
        self.clock += 1;
        let clock = self.clock;
        self.images.get_mut(key).map(|(kept, used)| {
            *used = clock;
            kept.clone()
        })
    }

    /// Keeps `kept`, then forgets the least recently asked for until all fit `bound`.
    fn put(&mut self, key: &str, kept: Kept, bound: usize) {
        self.clock += 1;
        self.weight += kept.image.bytes.len();
        if let Some((previous, _)) = self.images.insert(key.to_owned(), (kept, self.clock)) {
            self.weight -= previous.image.bytes.len();
        }
        while self.weight > bound {
            let Some(oldest) = self
                .images
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some((kept, _)) = self.images.remove(&oldest) {
                self.weight -= kept.image.bytes.len();
            }
        }
    }
}

/// The key of the image at `url`: the connection's whose attachment it is, if any, and the URL.
/// An attachment read with a token is never shown for the same URL out of its connection.
fn key(connection: Option<&str>, url: &str) -> String {
    format!("{}\n{url}", connection.unwrap_or_default())
}

impl Images {
    /// The images kept in `dir`, read through `fetch` when no connection's attachments.
    pub(crate) fn new(dir: PathBuf, fetch: Arc<dyn Fetch>) -> Self {
        Self {
            dir,
            fetch,
            max_bytes: MAX_BYTES,
            memory_bytes: MEMORY_BYTES,
            memory: Mutex::default(),
            failed: Mutex::new(Failures::new(retry_after())),
            reading: Mutex::default(),
            permits: tokio::sync::Semaphore::new(AT_ONCE),
        }
    }

    /// The same, keeping `max_bytes` on disk and `memory_bytes` in memory at most.
    #[cfg(test)]
    pub(crate) fn bounded(mut self, max_bytes: u64, memory_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self.memory_bytes = memory_bytes;
        self
    }

    /// What could not be had may be asked again: the connections changed.
    pub(crate) fn forget_failures(&self) {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner).forget();
    }

    /// What the images asked for from now on are asked of ([`get`](Self::get)): taken before looking
    /// at the connections.
    pub(crate) fn asking(&self) -> Asking {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner).asking()
    }

    /// Clears the directory of what is not to stay: the attachments of a connection no longer
    /// among `connections`, files no write finished, files of another format. Run as the
    /// engine starts, and as the connections change.
    pub(crate) async fn tidy(&self, connections: Vec<String>) {
        let dir = self.dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let known: Vec<String> = connections
                .iter()
                .map(|connection| connection_part(connection))
                .collect();
            let Ok(entries) = std::fs::read_dir(&dir) else {
                return;
            };
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let stays = match parse_name(&name) {
                    Some(Kind::Attachment(connection)) => known.contains(&connection),
                    Some(Kind::Other) => true,
                    // A write that may still be going on stays; one left long ago goes.
                    None if name.ends_with(PARTIAL) => entry
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age <= PARTIAL_LEFT_AFTER)),
                    None => false,
                };
                if !stays {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        })
        .await;
    }

    /// The image at `url`, at `now`, `asked` for by the user or not. Through the first of
    /// `connectors` (by connection; looked at after `asking`) whose attachment it is: kept, or read with its credentials.
    /// Any other: kept and fresh, or read without credentials when asked
    /// ([`reads_unasked`]), else [`ImageOutcome::AskFirst`]. Read once however many ask for it
    /// meanwhile; not asked again for [`IMAGE_RETRY`] once it failed.
    pub(crate) async fn get(
        &self,
        url: &str,
        connectors: &[(String, Arc<dyn Connector>)],
        asking: Asking,
        asked: bool,
        now: Timestamp,
    ) -> Result<ImageOutcome, Refused> {
        if !is_https(url) {
            return Err(Refused::new("not an https:// image"));
        }
        // Who claims it, without reading it yet.
        let claimed = connectors
            .iter()
            .find_map(|(connection, connector)| Some((connection.as_str(), connector.attachment(url, MAX_IMAGE)?)));
        let connection = claimed.as_ref().map(|(connection, _)| *connection);
        let key = key(connection, url);
        let kept = self.memory.lock().unwrap_or_else(PoisonError::into_inner).get(&key);
        if let Some(kept) = kept.filter(|kept| kept.fresh(now)) {
            return Ok(ImageOutcome::Image(kept.image));
        }
        let failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner).of(&key, now);
        if let Some(problem) = failed {
            return Err(Refused {
                problem,
                why: "failed a moment ago".to_owned(),
            });
        }
        let read = (key.clone(), asking);
        let waiting = {
            let mut reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(waiters) = reading.get_mut(&read) {
                let (sender, receiver) = futures::channel::oneshot::channel();
                waiters.push(sender);
                Some(receiver)
            } else {
                reading.insert(read.clone(), Vec::new());
                None
            }
        };
        if let Some(waiting) = waiting {
            return waiting.await.unwrap_or_else(|_| Err(Refused::new("its read stopped")));
        }
        let outcome = self.load(url, &key, claimed, asked, now).await;
        match &outcome {
            Ok(Some(kept)) => {
                self.memory
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .put(&key, kept.clone(), self.memory_bytes);
            }
            Ok(None) => {}
            Err(why) => {
                // The URL may name its owner: it is left out.
                tracing::debug!("an image could not be had: {}", why.why);
                self.failed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .add(asking, &key, now, why.problem);
            }
        }
        let outcome = outcome.map(|kept| kept.map_or(ImageOutcome::AskFirst, |kept| ImageOutcome::Image(kept.image)));
        let waiters = self
            .reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&read)
            .unwrap_or_default();
        for waiter in waiters {
            let _ = waiter.send(outcome.clone());
        }
        outcome
    }

    /// The image of `key` at `url`: from the disk when kept there and fresh, else read (through
    /// `claimed`, the connection whose attachment it is and its read) and kept; `None` when it
    /// may not be read unasked.
    async fn load(
        &self,
        url: &str,
        key: &str,
        claimed: Option<(
            &str,
            futures::future::BoxFuture<'_, gargouille_source::Result<Response>>,
        )>,
        asked: bool,
        now: Timestamp,
    ) -> Result<Option<Kept>, Refused> {
        let connection = claimed.as_ref().map(|(connection, _)| connection.to_string());
        let file = self.dir.join(file_name(connection.as_deref(), key));
        if let Some(kept) = kept(file.clone(), connection.is_some())
            .await
            .filter(|kept| kept.fresh(now))
        {
            return Ok(Some(kept));
        }
        if !reads_unasked(claimed.is_some()) && !asked {
            return Ok(None);
        }
        let permit = self.permits.acquire().await.map_err(|_| Refused::new("stopping"))?;
        let response = self.read(url, claimed.map(|(_, read)| read)).await?;
        drop(permit);
        let format = checked(&response)?;
        let kept = Kept {
            image: Image {
                format,
                bytes: response.body.into(),
            },
            read_at: now,
            attachment: connection.is_some(),
        };
        let (dir, bytes, max_bytes) = (self.dir.clone(), Arc::clone(&kept.image.bytes), self.max_bytes);
        let written = tokio::task::spawn_blocking(move || {
            write_atomically(&dir, &file, now, &bytes)?;
            evict(&dir, max_bytes);
            std::io::Result::Ok(())
        })
        .await;
        if let Ok(Err(error)) = written {
            tracing::warn!("cannot keep an image: {error}");
        }
        Ok(Some(kept))
    }

    /// Reads `url`: through `attachment`, its connection's read, else without credentials; a
    /// redirect handed back followed without credentials.
    async fn read(
        &self,
        url: &str,
        attachment: Option<futures::future::BoxFuture<'_, gargouille_source::Result<Response>>>,
    ) -> Result<Response, Refused> {
        let mut response = match attachment {
            Some(read) => tokio::time::timeout(TIMEOUT, read)
                .await
                .map_err(|_| Refused::new("timed out"))?
                .map_err(|error| refused(&error))?,
            None => self.fetch(url).await?,
        };
        for _ in 0..MAX_REDIRECTS {
            let Some(next) = response.redirect().map(str::to_owned) else {
                return Ok(response);
            };
            if !is_https(&next) {
                return Err(Refused::new("redirected off HTTPS"));
            }
            response = self.fetch(&next).await?;
        }
        Err(Refused::new("too many redirects"))
    }

    /// Reads `url` without any credentials.
    async fn fetch(&self, url: &str) -> Result<Response, Refused> {
        self.fetch
            .fetch(Request::get(url).timeout(TIMEOUT).max_body(MAX_IMAGE).redirect_back())
            .await
            .map_err(|error| refused(&error))
    }
}

fn refused(error: &gargouille_source::Error) -> Refused {
    Refused {
        problem: match error {
            gargouille_source::Error::TooLarge(_) => ImageProblem::TooLarge,
            _ => ImageProblem::Unavailable,
        },
        why: error.to_string(),
    }
}

/// The format of `response`'s image, or why it is none the app takes: its `Content-Type` (when
/// it says one) an image's, or bytes; never SVG; its content a PNG, JPEG, GIF or WebP.
pub(crate) fn checked(response: &Response) -> Result<ImageFormat, Refused> {
    if let Some(content_type) = response.header("content-type") {
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if mime.starts_with("image/svg") {
            return Err(Refused::not_drawn("SVG is not taken"));
        }
        let bytes = matches!(mime.as_str(), "application/octet-stream" | "binary/octet-stream");
        if !mime.starts_with("image/") && !bytes {
            return Err(Refused::not_drawn("not an image"));
        }
    }
    ImageFormat::of(&response.body).ok_or_else(|| Refused::not_drawn("not an image the app draws"))
}

/// The image kept in `file` (an `attachment`'s or not), used now; `None` when there is none, or
/// it is not one ([`HEADER`]).
async fn kept(file: PathBuf, attachment: bool) -> Option<Kept> {
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&file).ok()?;
        let read = bytes
            .strip_prefix(HEADER.as_slice())
            .and_then(|rest| Some((rest.get(..8)?, rest.get(8..)?)))
            .and_then(|(at, image)| Some((i64::from_le_bytes(at.try_into().ok()?), image)))
            .and_then(|(at, image)| Some((at, ImageFormat::of(image)?, image)));
        let Some((read_at, format, image)) = read else {
            let _ = std::fs::remove_file(&file);
            return None;
        };
        // When it was used: the least recently used go first.
        if let Ok(opened) = std::fs::File::options().write(true).open(&file) {
            let _ = opened.set_modified(SystemTime::now());
        }
        Some(Kept {
            image: Image {
                format,
                bytes: image.into(),
            },
            read_at: Timestamp(read_at),
            attachment,
        })
    })
    .await
    .ok()
    .flatten()
}

/// The hex SHA-256 of `text`.
fn hex_digest(text: &str) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// What names `connection` in its attachments' files: the first 16 hex digits of its id's
/// SHA-256 (never the id itself).
fn connection_part(connection: &str) -> String {
    hex_digest(connection)[..16].to_owned()
}

/// The file the image of `key` is kept in: `a-<connection>-<key>` for an attachment of
/// `connection`, `o-<key>` for any other, each the hex of a SHA-256, then [`EXTENSION`].
fn file_name(connection: Option<&str>, key: &str) -> String {
    match connection {
        Some(connection) => format!("a-{}-{}{EXTENSION}", connection_part(connection), hex_digest(key)),
        None => format!("o-{}{EXTENSION}", hex_digest(key)),
    }
}

/// Whose an image file is, by its name ([`file_name`]).
enum Kind {
    /// An attachment of the connection whose id's hash part this is.
    Attachment(String),
    /// Another host's image.
    Other,
}

/// What a name [`file_name`] gives says; `None` for any other name.
fn parse_name(name: &str) -> Option<Kind> {
    let hex = |part: &str, len: usize| {
        part.len() == len && part.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    let stem = name.strip_suffix(EXTENSION)?;
    if let Some(rest) = stem.strip_prefix("a-") {
        let (connection, key) = rest.split_once('-')?;
        return (hex(connection, 16) && hex(key, 64)).then(|| Kind::Attachment(connection.to_owned()));
    }
    stem.strip_prefix("o-").filter(|key| hex(key, 64)).map(|_| Kind::Other)
}

/// Writes the image `bytes`, read at `read_at`, to `file` in `dir` (made when missing) through a
/// temporary file renamed: a reader never sees half of it.
fn write_atomically(dir: &Path, file: &Path, read_at: Timestamp, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut partial = file.as_os_str().to_owned();
    partial.push(PARTIAL);
    let partial = PathBuf::from(partial);
    let mut written = Vec::with_capacity(HEADER.len() + 8 + bytes.len());
    written.extend_from_slice(HEADER);
    written.extend_from_slice(&read_at.0.to_le_bytes());
    written.extend_from_slice(bytes);
    std::fs::write(&partial, written)?;
    std::fs::rename(&partial, file)
}

/// Removes the least recently used images of `dir` until those left weigh `max_bytes` at most,
/// and the files a write left unfinished ([`PARTIAL_LEFT_AFTER`]).
fn evict(dir: &Path, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let Ok(metadata) = entry.metadata() else { continue };
        let Ok(modified) = metadata.modified() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(PARTIAL) {
            if modified.elapsed().is_ok_and(|age| age > PARTIAL_LEFT_AFTER) {
                let _ = std::fs::remove_file(entry.path());
            }
        } else if name.ends_with(EXTENSION) {
            files.push((modified, metadata.len(), entry.path()));
        }
    }
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    files.sort();
    for (_, size, path) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

fn is_https(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

#[cfg(test)]
mod tests;
