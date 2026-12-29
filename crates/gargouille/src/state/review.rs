//! A pull or merge request's review, as its tab reads it: its changes over the range picked,
//! read from the source when asked (each file's patch made ready off the main thread), and the
//! user's drafts and viewed files, read again when the engine says they changed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gargouille_engine::{Engine, Error};
use gargouille_model::{ChangeCommit, ChangeRange, ChangedFile, Changes, ItemKey, ReviewDraft, line_in_patch};
use gargouille_source::Error as SourceError;
use gpui_kit::{AppContext as _, Context, SharedString, Task};

/// A change's changes, with what each file shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFiles {
    /// As the source said.
    pub changes: Changes,
    /// Each file's patch, as `git diff` writes it (what a diff shows); `None` when not shown.
    pub patches: Vec<Option<SharedString>>,
    /// What identifies each file's change: viewed in this version, it stays viewed until it
    /// changes.
    pub versions: Vec<String>,
    /// The line each thread is drawn under: its own, when its file's patch shows it; `None` for
    /// one drawn on its file (its line gone, or not among those shown).
    pub thread_lines: Vec<Option<u32>>,
}

impl ReviewFiles {
    /// `changes`, each file's patch and version made ready: off the main thread, it may be large.
    #[must_use]
    pub fn new(changes: Changes) -> Self {
        let patches: Vec<Option<SharedString>> = changes
            .files
            .iter()
            .map(|file| file.git_patch().map(SharedString::from))
            .collect();
        let versions = changes
            .files
            .iter()
            .map(|file| {
                let patch = file.patch.as_deref().map_or_else(Vec::new, |patch| {
                    let mut marked = vec![1];
                    marked.extend_from_slice(patch.as_bytes());
                    marked
                });
                let (added, removed) = (file.added.to_string(), file.removed.to_string());
                let parts: [&[u8]; 4] = [
                    file.path.as_bytes(),
                    if patch.is_empty() { &[0] } else { &patch },
                    added.as_bytes(),
                    removed.as_bytes(),
                ];
                format!("{:016x}", fnv1a(&parts))
            })
            .collect();
        let by_path: HashMap<&str, &ChangedFile> =
            changes.files.iter().map(|file| (file.path.as_str(), file)).collect();
        let thread_lines = changes
            .threads
            .iter()
            .map(|thread| {
                let patch = by_path.get(thread.path.as_str())?.patch.as_deref()?;
                thread
                    .line
                    .filter(|&line| line_in_patch(patch, thread.side, line).is_some())
            })
            .collect();
        Self {
            changes,
            patches,
            versions,
            thread_lines,
        }
    }
}

/// FNV-1a (64 bits) of `parts`, a zero byte between them: what identifies a file's change in
/// the store, the same whatever the toolchain (Rust's own hasher may change between releases).
fn fnv1a(parts: &[&[u8]]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for (at, part) in parts.iter().enumerate() {
        let separator: &[u8] = if at == 0 { &[] } else { &[0] };
        for byte in separator.iter().chain(part.iter()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
    }
    hash
}

/// The changes of a review, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesRead {
    /// On their way.
    Reading,
    /// Read.
    Read(Arc<ReviewFiles>),
    /// They could not be read.
    Failed {
        /// Why, in the source's words.
        why: SharedString,
        /// The source does not have them (a commit the change lost to a later push), rather than
        /// being out of reach: read again, they would not be there either.
        gone: bool,
    },
}

/// A pull or merge request's review: shared by every view of it, kept current by the bridge.
pub struct ReviewModel {
    engine: Arc<Engine>,
    key: ItemKey,
    range: ChangeRange,
    changes: ChangesRead,
    /// The change's commits, as last read: still offered when a read fails.
    commits: Vec<ChangeCommit>,
    drafts: Vec<ReviewDraft>,
    /// Viewed files, by path: the version seen.
    viewed: HashMap<String, String>,
    /// The local files of the pictures of the threads' people kept, by the URL their source
    /// names; read again when the engine says the item's pictures changed.
    avatars: HashMap<String, Arc<Path>>,
    reading: Option<Task<()>>,
    /// The connections changed since the changes began to be read: a failure is of those before.
    outdated: bool,
    /// The pictures being read.
    reading_avatars: Option<Task<()>>,
    /// Drafts and viewed files being read; read again after when asked meanwhile.
    reading_own: Option<Task<()>>,
    again: bool,
}

impl std::fmt::Debug for ReviewModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewModel")
            .field("key", &self.key)
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

impl ReviewModel {
    /// The review of `key`, its changes over all its commits read now, with the drafts.
    pub(super) fn new(engine: Arc<Engine>, key: ItemKey, cx: &mut Context<Self>) -> Self {
        let mut model = Self {
            engine,
            key,
            range: ChangeRange::All,
            changes: ChangesRead::Reading,
            commits: Vec::new(),
            drafts: Vec::new(),
            viewed: HashMap::new(),
            avatars: HashMap::new(),
            reading: None,
            outdated: false,
            reading_avatars: None,
            reading_own: None,
            again: false,
        };
        model.read_changes(cx);
        model.refresh_own(cx);
        model
    }

    /// The pull or merge request.
    #[must_use]
    pub fn key(&self) -> &ItemKey {
        &self.key
    }

    /// The commits its changes cover.
    #[must_use]
    pub fn range(&self) -> &ChangeRange {
        &self.range
    }

    /// The change's commits, oldest first, as last read: kept while a read fails.
    #[must_use]
    pub fn commits(&self) -> &[ChangeCommit] {
        &self.commits
    }

    /// Its changes, as read.
    #[must_use]
    pub fn changes(&self) -> &ChangesRead {
        &self.changes
    }

    /// The line comments the user is writing, in the order written.
    #[must_use]
    pub fn drafts(&self) -> &[ReviewDraft] {
        &self.drafts
    }

    /// Whether file `path` was marked viewed in `version`.
    #[must_use]
    pub fn is_viewed(&self, path: &str, version: &str) -> bool {
        self.viewed.get(path).is_some_and(|seen| seen == version)
    }

    /// The local file of the picture at `url` (a thread comment's author's), once kept; their
    /// initials until then.
    #[must_use]
    pub fn avatar(&self, url: Option<&str>) -> Option<Arc<Path>> {
        self.avatars.get(url?).cloned()
    }

    /// Covers `range` now: its changes are read.
    pub fn set_range(&mut self, range: ChangeRange, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.read_changes(cx);
        }
    }

    /// Covers `range`, as [`set_range`](Self::set_range) does; over the same range, reads its
    /// changes again when they could not be read.
    pub fn cover(&mut self, range: ChangeRange, cx: &mut Context<Self>) {
        if self.range == range && matches!(self.changes, ChangesRead::Failed { .. }) {
            self.read_changes(cx);
        } else {
            self.set_range(range, cx);
        }
    }

    /// The connections changed: what could not be read is, once it could not if it is being read.
    pub(super) fn connections_changed(&mut self, cx: &mut Context<Self>) {
        self.outdated = matches!(self.changes, ChangesRead::Reading);
        self.read_if_failed(cx);
    }

    /// Reads the changes that could not be read, unless their source does not have them.
    fn read_if_failed(&mut self, cx: &mut Context<Self>) {
        if matches!(self.changes, ChangesRead::Failed { gone: false, .. }) {
            self.read_changes(cx);
        }
    }

    /// Reads the changes over all the commits again, or lets the read doing so end.
    pub fn read_all(&mut self, cx: &mut Context<Self>) {
        if self.range != ChangeRange::All {
            self.set_range(ChangeRange::All, cx);
        } else if !matches!(self.changes, ChangesRead::Reading) {
            self.read_changes(cx);
        }
    }

    /// Reads the changes again, over the same range.
    pub fn read_changes(&mut self, cx: &mut Context<Self>) {
        self.changes = ChangesRead::Reading;
        self.outdated = false;
        cx.notify();
        let (engine, key, range) = (Arc::clone(&self.engine), self.key.clone(), self.range.clone());
        // Replaced by a later read: the earlier one is dropped with its task.
        self.reading = Some(cx.spawn(async move |model, cx| {
            let read = match engine.review_changes(key, range).await {
                Ok(changes) => {
                    let files = cx.background_spawn(async move { ReviewFiles::new(changes) }).await;
                    ChangesRead::Read(Arc::new(files))
                }
                Err(error) => ChangesRead::Failed {
                    why: error.to_string().into(),
                    gone: matches!(error, Error::Source(SourceError::NotFound)),
                },
            };
            let _ = model.update(cx, |model, cx| {
                if let ChangesRead::Read(files) = &read {
                    model.commits.clone_from(&files.changes.commits);
                }
                model.changes = read;
                model.reading = None;
                if model.outdated {
                    model.read_if_failed(cx);
                }
                model.refresh_avatars(cx);
                cx.notify();
            });
        }));
    }

    /// Reads again the local files of the threads' people's pictures (the changes were read, or
    /// the engine said the item's pictures changed).
    pub(super) fn refresh_avatars(&mut self, cx: &mut Context<Self>) {
        let ChangesRead::Read(files) = &self.changes else {
            return;
        };
        let mut urls: Vec<String> = Vec::new();
        for url in files
            .changes
            .threads
            .iter()
            .flat_map(|thread| &thread.comments)
            .filter_map(|comment| comment.avatar.as_ref())
        {
            if !urls.contains(url) {
                urls.push(url.clone());
            }
        }
        if urls.is_empty() {
            return;
        }
        let engine = Arc::clone(&self.engine);
        // Replaced by a later read: the earlier one is dropped with its task.
        self.reading_avatars = Some(cx.spawn(async move |model, cx| {
            let read = engine.avatars(urls).await;
            let _ = model.update(cx, |model, cx| {
                model.reading_avatars = None;
                match read {
                    Ok(read) => {
                        let read: HashMap<String, Arc<Path>> = read
                            .into_iter()
                            .map(|(url, file)| (url, Arc::from(file.as_path())))
                            .collect();
                        if read != model.avatars {
                            model.avatars = read;
                            cx.notify();
                        }
                    }
                    Err(error) => tracing::warn!("cannot read the review's pictures: {error}"),
                }
            });
        }));
    }

    /// Reads the drafts and the viewed files again (the engine said they changed).
    pub(super) fn refresh_own(&mut self, cx: &mut Context<Self>) {
        if self.reading_own.is_some() {
            self.again = true;
            return;
        }
        let (engine, key) = (Arc::clone(&self.engine), self.key.clone());
        self.reading_own = Some(cx.spawn(async move |model, cx| {
            let drafts = engine.review_drafts(key.clone()).await;
            let viewed = engine.viewed_files(key).await;
            let _ = model.update(cx, |model, cx| {
                model.reading_own = None;
                match drafts {
                    Ok(drafts) if drafts != model.drafts => {
                        model.drafts = drafts;
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(error) => tracing::warn!("cannot read the review's drafts: {error}"),
                }
                match viewed {
                    Ok(viewed) => {
                        let viewed: HashMap<String, String> = viewed.into_iter().collect();
                        if viewed != model.viewed {
                            model.viewed = viewed;
                            cx.notify();
                        }
                    }
                    Err(error) => tracing::warn!("cannot read the files viewed: {error}"),
                }
                if std::mem::take(&mut model.again) {
                    model.refresh_own(cx);
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use gargouille_model::{FileStatus, ReviewThread, Side};

    use super::*;

    fn file(patch: Option<&str>) -> ChangedFile {
        ChangedFile {
            path: "src/lib.rs".into(),
            old_path: None,
            status: FileStatus::Modified,
            added: 1,
            removed: 0,
            patch: patch.map(str::to_owned),
        }
    }

    #[test]
    fn a_thread_is_under_its_line_only_when_the_patch_shows_it() {
        let thread = |path: &str, side, line| ReviewThread {
            id: "t".into(),
            path: path.into(),
            side,
            line,
            start_line: None,
            outdated: false,
            resolved: false,
            comments: Vec::new(),
        };
        let mut binary = file(None);
        binary.path = "logo.png".into();
        let read = ReviewFiles::new(Changes {
            files: vec![file(Some("@@ -10 +10,2 @@\n a\n+b\n")), binary],
            threads: vec![
                thread("src/lib.rs", Side::New, Some(11)),
                thread("src/lib.rs", Side::Old, Some(10)),
                thread("src/lib.rs", Side::Old, Some(11)),
                thread("src/lib.rs", Side::New, Some(400)),
                thread("src/lib.rs", Side::New, None),
                thread("logo.png", Side::New, Some(1)),
                thread("left/out.rs", Side::New, Some(1)),
            ],
            ..Changes::default()
        });
        assert_eq!(read.thread_lines, [Some(11), Some(10), None, None, None, None, None]);
    }

    #[test]
    fn a_files_version_changes_with_its_patch() {
        let read = |patch| {
            ReviewFiles::new(Changes {
                files: vec![file(patch)],
                ..Changes::default()
            })
        };
        let first = read(Some("@@ -1 +1,2 @@\n a\n+b\n"));
        assert!(
            first.patches[0]
                .as_deref()
                .is_some_and(|patch| patch.starts_with("diff --git a/src/lib.rs b/src/lib.rs\n"))
        );
        assert_eq!(first.versions, read(Some("@@ -1 +1,2 @@\n a\n+b\n")).versions);
        assert_ne!(first.versions, read(Some("@@ -1 +1,2 @@\n a\n+c\n")).versions);
        assert_eq!(read(None).patches, [None]);
    }

    #[test]
    fn a_files_version_is_the_same_whatever_the_toolchain() {
        // Kept in the store: FNV-1a of the path, the patch and the counts, not Rust's hasher,
        // whose algorithm may change between releases.
        let read = |patch| {
            ReviewFiles::new(Changes {
                files: vec![file(patch)],
                ..Changes::default()
            })
        };
        assert_eq!(read(Some("@@ -1 +1,2 @@\n a\n+b\n")).versions, ["f5f559e2edf425dc"]);
        assert_eq!(read(None).versions, ["9641bbc2d1e3f655"]);
    }
}
