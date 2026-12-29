//! People's pictures (#521): the avatars the sources name (a reviewer's, a comment author's, an
//! item's author's), read in the background and kept on disk, in the cache directory, for the
//! app to draw from a local file. Nothing is read on the UI thread: an item's people's once it is
//! opened, the authors of the rows a list returns once it is read (#600), in the background.
//!
//! A picture on a connection's own host (a self-hosted instance's) is read through the
//! connection, with its token ([`Connector::picture`]); any other (the source's avatar host, a
//! CDN) without credentials ([`Fetch`]). HTTPS only, [`MAX_PICTURE`] at most, refused while it is
//! read. What is kept is bounded ([`MAX_BYTES`]: the least recently shown go first); a picture is
//! read again after a day, conditionally on its `ETag`. Whatever fails (offline, not a picture,
//! too large) is left to the initials, and not asked again for a while.
//!
//! Each file is named after its content: the app draws a file once per session, by its path, so a
//! changed picture is given under a new one.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use gargouille_model::{Item, ItemKey, ReviewThread, Section, Timestamp};
use gargouille_source::Connector;
use gargouille_source::http::{Fetch, MAX_PICTURE, Request, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::failures::{Asking, Failures};

/// What the pictures kept may weigh together, at most.
pub(crate) const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// How long a picture is shown before it is asked again (conditionally).
const FRESH_FOR: i64 = 24 * 60 * 60 * 1000;

/// How long a picture that could not be read waits before it is asked again.
const RETRY_AFTER: i64 = 60 * 60 * 1000;

/// How long reading one picture may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// How many pictures are read at the same time, at most, across every read (a list's authors
/// may be many).
const AT_ONCE: usize = 4;

/// How long after a picture is shown the index is written down: the pictures shown meanwhile
/// (an item's, a page's) are written at once.
const SHOWN_SAVED_AFTER: Duration = Duration::from_secs(30);

/// The index of the pictures kept, in the directory.
const INDEX: &str = "index.json";

/// The index's format: another one is a cache to start again.
const INDEX_VERSION: u32 = 1;

/// A picture's file's extension, after the hex SHA-256 of its content.
const EXTENSION: &str = ".picture";

/// The pictures kept on disk, and what is being read.
pub(crate) struct Avatars {
    dir: PathBuf,
    /// How a picture off every connection's host is reached: without credentials.
    fetch: Arc<dyn Fetch>,
    max_bytes: u64,
    /// The index, read on first use; held while it changes, never while a picture is read.
    index: Arc<tokio::sync::Mutex<Option<Index>>>,
    /// The pictures being read, and when the ones that failed did.
    reads: Mutex<Reads>,
    /// Whether the index is to be written down, [`SHOWN_SAVED_AFTER`] after a picture was shown.
    saving: Arc<AtomicBool>,
    /// The reads in flight, across every caller: [`AT_ONCE`] at most.
    permits: tokio::sync::Semaphore,
    /// What the lists asked for, not read yet ([`Avatars::want`]).
    lists: Mutex<Lists>,
    /// Wakes [`run_lists`] when the lists ask for a picture.
    lists_wake: tokio::sync::Notify,
}

/// What a picture read leaves: the items to tell, and the file it replaced, when another.
type Settled = (Vec<ItemKey>, Option<String>);

/// The pictures the lists' rows asked for, each once, in the order they asked.
#[derive(Debug, Default)]
struct Lists {
    wanted: Vec<(String, ItemKey, String)>,
    asked: std::collections::HashSet<(String, ItemKey, String)>,
    /// When the earliest of their rows was shown.
    since: Option<Timestamp>,
}

impl std::fmt::Debug for Avatars {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Avatars")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Reads {
    /// Each picture being read, by its URL and what it is asked of, with the items waiting for it
    /// (who asked first, and who asked while it was read): once the connections changed, a read from
    /// before is not waited for.
    reading: HashMap<(String, Asking), Vec<ItemKey>>,
    failed: Failures<()>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Index {
    version: u32,
    /// Each picture kept, by the URL its source names.
    pictures: BTreeMap<String, Kept>,
    /// Whether it changed since it was written (a picture shown).
    #[serde(skip)]
    dirty: bool,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            version: INDEX_VERSION,
            pictures: BTreeMap::new(),
            dirty: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    /// Its file, in the directory: named after its content ([`file_name`]).
    file: String,
    /// Its `ETag`, to ask whether it changed.
    etag: Option<String>,
    /// When it was read, or confirmed unchanged.
    read_at: Timestamp,
    /// When it was last shown (or read).
    used_at: Timestamp,
    /// What it weighs.
    size: u64,
}

impl Avatars {
    /// The pictures kept in `dir`, read through `fetch` when off every connection's host.
    pub(crate) fn new(dir: PathBuf, fetch: Arc<dyn Fetch>) -> Self {
        Self {
            dir,
            fetch,
            max_bytes: MAX_BYTES,
            index: Arc::new(tokio::sync::Mutex::new(None)),
            reads: Mutex::new(Reads {
                reading: HashMap::new(),
                failed: Failures::new(RETRY_AFTER),
            }),
            saving: Arc::new(AtomicBool::new(false)),
            permits: tokio::sync::Semaphore::new(AT_ONCE),
            lists: Mutex::default(),
            lists_wake: tokio::sync::Notify::new(),
        }
    }

    /// The same, keeping at most `max_bytes`.
    #[cfg(test)]
    pub(crate) fn max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// The local files of the pictures of `urls` kept, by URL; the others are not there yet.
    pub(crate) async fn cached(&self, urls: &[String]) -> HashMap<String, PathBuf> {
        self.cached_at(urls, Timestamp::now()).await
    }

    pub(crate) async fn cached_at(&self, urls: &[String], now: Timestamp) -> HashMap<String, PathBuf> {
        let mut index = self.index.lock().await;
        let index = self.loaded(&mut index).await;
        let mut shown = HashMap::new();
        for url in urls {
            if let Some(kept) = index.pictures.get_mut(url) {
                if kept.used_at != now {
                    kept.used_at = now;
                    index.dirty = true;
                }
                shown.insert(url.clone(), self.dir.join(&kept.file));
            }
        }
        if index.dirty {
            self.save_later();
        }
        shown
    }

    /// Writes the index down [`SHOWN_SAVED_AFTER`] from now, unless that is already planned:
    /// when the pictures were shown outlives a restart without a write each time.
    fn save_later(&self) {
        if self.saving.swap(true, Ordering::AcqRel) {
            return;
        }
        let (index, dir, saving) = (Arc::clone(&self.index), self.dir.clone(), Arc::clone(&self.saving));
        tokio::spawn(async move {
            tokio::time::sleep(SHOWN_SAVED_AFTER).await;
            let mut index = index.lock().await;
            saving.store(false, Ordering::Release);
            if let Some(index) = index.as_mut().filter(|index| index.dirty)
                && let Err(error) = save(&dir, index).await
            {
                tracing::warn!("cannot write the pictures' index: {error}");
            }
        });
    }

    /// Asks for the pictures `wanted` names, each by the connection and the item of a row a list
    /// returned shown at `shown_at`, not kept: read by [`run_lists`], one read at a time.
    pub(crate) fn want(&self, wanted: Vec<(String, ItemKey, String)>, shown_at: Timestamp) {
        if wanted.is_empty() {
            return;
        }
        {
            let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
            lists.since = Some(lists.since.map_or(shown_at, |since| since.min(shown_at)));
            for one in wanted {
                if lists.asked.insert(one.clone()) {
                    lists.wanted.push(one);
                }
            }
        }
        self.lists_wake.notify_one();
    }

    /// What the lists asked for since last taken, in the order they asked, and since when their
    /// rows were shown.
    fn take_wanted(&self) -> (Vec<(String, ItemKey, String)>, Option<Timestamp>) {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        lists.asked.clear();
        (std::mem::take(&mut lists.wanted), lists.since.take())
    }

    /// Reads, the same way, each picture `wanted` names for an item: [`fetch_each`](Self::fetch_each)
    /// at `now`; the items whose pictures are new or changed.
    #[cfg(test)]
    pub(crate) async fn fetch_at(
        &self,
        connector: &dyn Connector,
        key: &ItemKey,
        urls: Vec<String>,
        now: Timestamp,
    ) -> Vec<ItemKey> {
        let wanted = urls.into_iter().map(|url| (key.clone(), url)).collect();
        let mut told: Vec<ItemKey> = Vec::new();
        self.fetch_each(connector, self.asking(), wanted, now, now, &mut |keys| {
            for key in keys {
                if !told.contains(&key) {
                    told.push(key);
                }
            }
        })
        .await;
        told
    }

    /// Reads the pictures `wanted` names, each by an item that shows it, through `connector`
    /// (their source's connection) on its host, without credentials elsewhere: those not kept
    /// yet, or kept for longer than a day. Each URL is read once however many items show it, and
    /// not while another read reads it (its items are told with that one); [`AT_ONCE`] at most
    /// at the same time across every read.
    ///
    /// Each picture new or changed is `told` with its items as soon as it is kept, in the order
    /// the reads end. What is shown since `shown_since` stays: a picture is neither read once it
    /// fills the cache nor kept when it would not fit beside it ([`MAX_BYTES`]), so that a list
    /// larger than the cache does not read its pictures over and over.
    pub(crate) async fn fetch_each(
        &self,
        connector: &dyn Connector,
        asking: Asking,
        wanted: Vec<(ItemKey, String)>,
        now: Timestamp,
        shown_since: Timestamp,
        told: &mut (dyn FnMut(Vec<ItemKey>) + Send),
    ) {
        let wanted = by_url(wanted);
        if wanted.is_empty() {
            return;
        }
        // Each URL is claimed once its read may start: an item opened meanwhile reads (or waits
        // for) its own pictures without waiting for the ones queued before them here. Everything
        // that takes the index happens in these futures, all polled together: none waits for
        // one that is not polled.
        let reads: Vec<BoxFuture<'_, Option<Settled>>> = wanted
            .into_iter()
            .map(|(url, keys)| {
                async move {
                    let permit = self.permits.acquire().await.ok()?;
                    let etag = self.claim(&url, asking, keys, now, shown_since).await?;
                    let read = self.read(connector, &url, etag.as_deref()).await;
                    drop(permit);
                    Some(self.settle(&url, asking, read, now, shown_since).await)
                }
                .boxed()
            })
            .collect();
        let mut reads = futures::stream::iter(reads).buffer_unordered(AT_ONCE);
        let mut replaced = Vec::new();
        let mut settled = false;
        while let Some(done) = reads.next().await {
            let Some((keys, previous)) = done else {
                continue;
            };
            settled = true;
            replaced.extend(previous);
            if !keys.is_empty() {
                told(keys);
            }
        }
        drop(reads);
        if !settled {
            return;
        }
        let mut index = self.index.lock().await;
        let index = self.loaded(&mut index).await;
        let evicted = evict(index, self.max_bytes);
        if let Err(error) = save(&self.dir, index).await {
            tracing::warn!("cannot write the pictures' index: {error}");
        }
        // Once the index no longer names them: the files no picture kept uses.
        for file in replaced.into_iter().chain(evicted) {
            if !index.pictures.values().any(|kept| kept.file == file) {
                let _ = tokio::fs::remove_file(self.dir.join(&file)).await;
            }
        }
    }

    /// Whether `url` is to be read now for `keys`: its `ETag` when it is (the read is then
    /// `url`'s, `keys` told when it ends). Not when another read reads it (`keys` then wait for
    /// that one), it is no HTTPS, it failed a while ago, it is kept and fresh, or what is shown
    /// since `shown_since` fills the cache.
    async fn claim(
        &self,
        url: &str,
        asking: Asking,
        keys: Vec<ItemKey>,
        now: Timestamp,
        shown_since: Timestamp,
    ) -> Option<Option<String>> {
        let mut index = self.index.lock().await;
        let index = self.loaded(&mut index).await;
        let mut reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(waiting) = reads.reading.get_mut(&(url.to_owned(), asking)) {
            for key in keys {
                if !waiting.contains(&key) {
                    waiting.push(key);
                }
            }
            return None;
        }
        let kept = index.pictures.get(url);
        if !is_https(url)
            || reads.failed.of(url, now).is_some()
            || kept.is_some_and(|kept| now.0.saturating_sub(kept.read_at.0) < FRESH_FOR)
            || shown_weight(index, shown_since, url) >= self.max_bytes
        {
            return None;
        }
        let etag = kept.and_then(|kept| kept.etag.clone());
        reads.reading.insert((url.to_owned(), asking), keys);
        Some(etag)
    }

    /// Keeps what was `read` of `url`: the items to tell, those that waited for it, when it is
    /// new or changed; and the file it had before, when another.
    async fn settle(
        &self,
        url: &str,
        asking: Asking,
        read: gargouille_source::Result<Response>,
        now: Timestamp,
        shown_since: Timestamp,
    ) -> Settled {
        let mut index = self.index.lock().await;
        let index = self.loaded(&mut index).await;
        let waiting = self
            .reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reading
            .remove(&(url.to_owned(), asking))
            .unwrap_or_default();
        match read {
            Ok(response) if response.not_modified() => {
                if let Some(kept) = index.pictures.get_mut(url) {
                    kept.read_at = now;
                }
                (Vec::new(), None)
            }
            Ok(response) if is_picture(&response.body) => {
                let size = u64::try_from(response.body.len()).unwrap_or(u64::MAX);
                // It would push out a picture shown: left to the initials for a while.
                if shown_weight(index, shown_since, url).saturating_add(size) > self.max_bytes {
                    self.failed(url, asking, now, "no room beside the pictures shown");
                    return (Vec::new(), None);
                }
                match self.keep(index, url, &response, now).await {
                    Ok(previous) => (waiting, previous),
                    Err(error) => {
                        tracing::warn!("cannot keep a picture: {error}");
                        (Vec::new(), None)
                    }
                }
            }
            Ok(_) => {
                self.failed(url, asking, now, "not a picture");
                (Vec::new(), None)
            }
            Err(error) => {
                self.failed(url, asking, now, &error.to_string());
                (Vec::new(), None)
            }
        }
    }

    /// Reads `url`: through `connector` on its host, without credentials elsewhere.
    async fn read(
        &self,
        connector: &dyn Connector,
        url: &str,
        etag: Option<&str>,
    ) -> gargouille_source::Result<Response> {
        if let Some(read) = connector.picture(url, etag) {
            return tokio::time::timeout(TIMEOUT, read)
                .await
                .map_err(|_| gargouille_source::Error::Unreachable("timed out".to_owned()))?;
        }
        self.fetch
            .fetch(
                Request::get(url)
                    .etag(etag.map(str::to_owned))
                    .timeout(TIMEOUT)
                    .max_body(MAX_PICTURE),
            )
            .await
    }

    /// The pictures that could not be read may be asked again: the connections changed.
    pub(crate) fn forget_failures(&self) {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed
            .forget();
    }

    /// What the pictures asked for from now on are asked of: taken before looking at the connection
    /// that reads them.
    pub(crate) fn asking(&self) -> Asking {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed
            .asking()
    }

    fn failed(&self, url: &str, asking: Asking, now: Timestamp, why: &str) {
        // The URL may name its owner: it is left out.
        tracing::debug!("a picture could not be read: {why}");
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed
            .add(asking, url, now, ());
    }

    /// Writes `response`'s picture of `url` to the file named after its content; the file it
    /// had before, when another.
    async fn keep(
        &self,
        index: &mut Index,
        url: &str,
        response: &Response,
        now: Timestamp,
    ) -> std::io::Result<Option<String>> {
        let file = file_name(&response.body);
        if !tokio::fs::try_exists(self.dir.join(&file)).await.unwrap_or(false) {
            write_atomically(&self.dir, &file, &response.body).await?;
        }
        let previous = index.pictures.insert(
            url.to_owned(),
            Kept {
                file: file.clone(),
                etag: response.etag().map(str::to_owned),
                read_at: now,
                used_at: now,
                size: u64::try_from(response.body.len()).unwrap_or(u64::MAX),
            },
        );
        Ok(previous
            .map(|previous| previous.file)
            .filter(|previous| *previous != file))
    }

    /// The index, read from the directory on first use. One that cannot be read, or of another
    /// format, starts the cache again: the pictures are read again when shown.
    async fn loaded<'a>(&self, index: &'a mut Option<Index>) -> &'a mut Index {
        if index.is_none() {
            *index = Some(self.load().await);
        }
        index.get_or_insert_default()
    }

    async fn load(&self) -> Index {
        let text = match tokio::fs::read(self.dir.join(INDEX)).await {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Index::default(),
            Err(error) => {
                tracing::warn!("cannot read the pictures' index: {error}");
                return self.start_again().await;
            }
        };
        match serde_json::from_slice::<Index>(&text) {
            // Every file a picture's name: nothing outside the directory is shown or removed.
            Ok(mut index)
                if index.version == INDEX_VERSION && index.pictures.values().all(|kept| is_file_name(&kept.file)) =>
            {
                let mut gone = Vec::new();
                for (url, kept) in &index.pictures {
                    if !tokio::fs::try_exists(self.dir.join(&kept.file)).await.unwrap_or(false) {
                        gone.push(url.clone());
                    }
                }
                for url in gone {
                    index.pictures.remove(&url);
                }
                index
            }
            _ => self.start_again().await,
        }
    }

    /// Empties the directory: what is in it is not known.
    async fn start_again(&self) -> Index {
        if let Err(error) = tokio::fs::remove_dir_all(&self.dir).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("cannot empty the pictures' directory: {error}");
        }
        Index::default()
    }
}

/// Forgets the least recently shown pictures until the files kept fit `max_bytes` (a file two
/// URLs share counted once); the files no picture left uses, to remove once the index is written.
fn evict(index: &mut Index, max_bytes: u64) -> Vec<String> {
    let mut files: HashMap<String, (usize, u64)> = HashMap::new();
    for kept in index.pictures.values() {
        files.entry(kept.file.clone()).or_insert((0, kept.size)).0 += 1;
    }
    let mut total: u64 = files.values().map(|(_, size)| size).sum();
    let mut order: Vec<(Timestamp, String)> = index
        .pictures
        .iter()
        .map(|(url, kept)| (kept.used_at, url.clone()))
        .collect();
    order.sort();
    let mut unused = Vec::new();
    for (_, url) in order {
        if total <= max_bytes {
            break;
        }
        let Some(kept) = index.pictures.remove(&url) else {
            continue;
        };
        if let Some((users, size)) = files.get_mut(&kept.file) {
            *users -= 1;
            if *users == 0 {
                total = total.saturating_sub(*size);
                unused.push(kept.file);
            }
        }
    }
    unused
}

async fn save(dir: &Path, index: &mut Index) -> std::io::Result<()> {
    let text = serde_json::to_vec(index).map_err(std::io::Error::other)?;
    write_atomically(dir, INDEX, &text).await?;
    index.dirty = false;
    Ok(())
}

/// The file `picture` is kept in: the hex SHA-256 of its content, and [`EXTENSION`].
fn file_name(picture: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut name = String::with_capacity(64 + EXTENSION.len());
    for byte in Sha256::digest(picture) {
        let _ = write!(name, "{byte:02x}");
    }
    name.push_str(EXTENSION);
    name
}

/// Whether `file` is a name [`file_name`] gives: one file in the directory, never a path
/// elsewhere.
fn is_file_name(file: &str) -> bool {
    file.strip_suffix(EXTENSION)
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// Writes `bytes` to `name` in `dir` (made when missing) through a temporary file renamed: a
/// reader never sees half of it.
async fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    tokio::fs::create_dir_all(dir).await?;
    let partial = dir.join(format!("{name}.partial"));
    tokio::fs::write(&partial, bytes).await?;
    tokio::fs::rename(&partial, dir.join(name)).await
}

fn is_https(url: &str) -> bool {
    url.starts_with("https://")
}

/// Whether `bytes` are a picture the app draws: PNG, JPEG, GIF or WebP.
fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP")
}

/// Reads the pictures of item `key`'s people (its author, reviewers and comment authors, as
/// stored) not kept yet, through its connection; publishes [`Changed::Avatars`] for it when one
/// is new or changed. Failures are left to the initials.
///
/// [`Changed::Avatars`]: crate::Changed::Avatars
pub(crate) async fn opened(shared: Arc<crate::Shared>, key: ItemKey) {
    let lookup = key.clone();
    let stored = shared
        .store(move |store| {
            store.read(|r| {
                let Some(item) = r.item(&lookup)? else {
                    return Ok(None);
                };
                let sections = r.details(&lookup)?.map_or_default(|details| details.sections);
                Ok(Some((item, sections)))
            })
        })
        .await;
    let (item, sections) = match stored {
        Ok(Some(stored)) => stored,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!("cannot read an item's people: {error}");
            return;
        }
    };
    let urls = of(&item, &sections);
    read(&shared, &item.connection, &key, urls).await;
}

/// Reads the pictures the lists' rows asked for ([`Avatars::want`]), one read at a time, through
/// their connections; publishes [`Changed::Avatars`] for each item as soon as its author's is
/// new or changed. Failures are left to the initials. Runs for as long as the engine.
///
/// [`Changed::Avatars`]: crate::Changed::Avatars
pub(crate) async fn run_lists(shared: Arc<crate::Shared>) {
    loop {
        shared.avatars.lists_wake.notified().await;
        let (wanted, since) = shared.avatars.take_wanted();
        let Some(since) = since else {
            continue;
        };
        let mut by_connection: Vec<(String, Vec<(ItemKey, String)>)> = Vec::new();
        for (connection, key, url) in wanted {
            match by_connection.iter_mut().find(|(known, _)| *known == connection) {
                Some((_, wanted)) => wanted.push((key, url)),
                None => by_connection.push((connection, vec![(key, url)])),
            }
        }
        for (connection, wanted) in by_connection {
            fetch_and_tell(&shared, &connection, wanted, since).await;
        }
    }
}

/// Reads the pictures of `urls`, named by item `key` (of `connection`), not kept yet, through
/// its connection; publishes [`Changed::Avatars`] for `key` when one is new or changed, and for
/// the items that asked for one while it was read.
///
/// [`Changed::Avatars`]: crate::Changed::Avatars
pub(crate) async fn read(shared: &crate::Shared, connection: &str, key: &ItemKey, urls: Vec<String>) {
    let wanted = urls.into_iter().map(|url| (key.clone(), url)).collect();
    fetch_and_tell(shared, connection, wanted, Timestamp::now()).await;
}

/// Reads the pictures `wanted` names through `connection` ([`Avatars::fetch_each`], what is
/// shown since `shown_since` kept), publishing [`Changed::Avatars`] for the items of each
/// picture kept as soon as it is.
///
/// [`Changed::Avatars`]: crate::Changed::Avatars
async fn fetch_and_tell(
    shared: &crate::Shared,
    connection: &str,
    wanted: Vec<(ItemKey, String)>,
    shown_since: Timestamp,
) {
    if wanted.is_empty() {
        return;
    }
    let asking = shared.avatars.asking();
    let Ok(connector) = shared.connector(connection) else {
        return;
    };
    let (sender, mut receiver) = futures::channel::mpsc::unbounded::<Vec<ItemKey>>();
    let fetching = async move {
        shared
            .avatars
            .fetch_each(
                connector.as_ref(),
                asking,
                wanted,
                Timestamp::now(),
                shown_since,
                &mut |keys| {
                    let _ = sender.unbounded_send(keys);
                },
            )
            .await;
        // The sender goes: the telling below ends.
    };
    let telling = async {
        while let Some(keys) = receiver.next().await {
            let keys = keys.iter().map(ItemKey::to_string).collect();
            shared.publish_unrecorded_all(crate::Changed::Avatars, keys).await;
        }
    };
    futures::join!(fetching, telling);
}

/// `wanted` by URL, each once with the items that show it, in the order first asked.
fn by_url(wanted: Vec<(ItemKey, String)>) -> Vec<(String, Vec<ItemKey>)> {
    let mut urls: Vec<(String, Vec<ItemKey>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (key, url) in wanted {
        if let Some(&index) = at.get(&url) {
            if !urls[index].1.contains(&key) {
                urls[index].1.push(key);
            }
        } else {
            at.insert(url.clone(), urls.len());
            urls.push((url, vec![key]));
        }
    }
    urls
}

/// What the pictures shown since `since` weigh, `url`'s left out (a file two URLs share counted
/// once): what stays in the cache.
fn shown_weight(index: &Index, since: Timestamp, url: &str) -> u64 {
    let mut files: HashMap<&str, u64> = HashMap::new();
    for (shown, kept) in &index.pictures {
        if shown != url && kept.used_at >= since {
            files.insert(&kept.file, kept.size);
        }
    }
    files.values().sum()
}

/// The pictures the comments of `threads` name, each once.
pub(crate) fn of_threads(threads: &[ReviewThread]) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    for url in threads
        .iter()
        .flat_map(|thread| &thread.comments)
        .filter_map(|comment| comment.avatar.as_ref())
    {
        if !urls.contains(url) {
            urls.push(url.clone());
        }
    }
    urls
}

/// The pictures `item` and its `sections` name: its author's, its reviewers', its comment
/// authors', each once.
pub(crate) fn of(item: &Item, sections: &[Section]) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let mut add = |url: &Option<String>| {
        if let Some(url) = url
            && !urls.contains(url)
        {
            urls.push(url.clone());
        }
    };
    add(&item.author_avatar);
    for section in sections {
        match section {
            Section::Reviews(reviews) => reviews.reviewers.iter().for_each(|review| add(&review.avatar)),
            Section::Discussion(discussion) => discussion.comments.iter().for_each(|comment| add(&comment.avatar)),
            _ => {}
        }
    }
    urls
}

#[cfg(test)]
mod tests;
