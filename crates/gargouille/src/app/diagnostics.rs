//! What Gargouille logs, and where: to stderr and to a size-capped file in the platform's state
//! folder (`logs/gargouille.log`, the older ones `gargouille.log.1`…), at the level `RUST_LOG`
//! says (`info` without it). At `debug`, spans say how long the work they cover took (a feed's
//! sync round with its requests, an item's details read, a brief, a store write, a bridge's
//! change batch) as they close. Nothing secret is logged: no token, header value or account
//! name; URLs without their query; an item's title never at `info`.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tracing::Subscriber;
use tracing::span::{Attributes, Id, Record};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

/// The log file's name, in the logs folder.
pub const LOG_FILE: &str = "gargouille.log";
/// How large the log file grows before it is set aside for a new one.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// How many files set aside are kept: `gargouille.log.1` (the latest) to `gargouille.log.3`.
pub const KEEP: usize = 3;
/// What is logged without `RUST_LOG`.
pub const DEFAULT_LEVEL: &str = "info";

/// The filter for `spec` (what `RUST_LOG` says), and why it was refused when it was: then
/// [`DEFAULT_LEVEL`] holds.
#[must_use]
pub fn filter(spec: Option<&str>) -> (EnvFilter, Option<String>) {
    match spec.map(str::trim).filter(|spec| !spec.is_empty()) {
        None => (EnvFilter::new(DEFAULT_LEVEL), None),
        Some(spec) => match EnvFilter::try_new(spec) {
            Ok(filter) => (filter, None),
            Err(error) => (EnvFilter::new(DEFAULT_LEVEL), Some(error.to_string())),
        },
    }
}

/// A log file that is set aside once it would pass `max_bytes`: `name` becomes `name.1`, which
/// becomes `name.2`…, the oldest past `keep` deleted. A line is never split across two files.
#[derive(Debug)]
pub struct RollingFile {
    dir: PathBuf,
    name: String,
    max_bytes: u64,
    keep: usize,
    file: File,
    written: u64,
}

impl RollingFile {
    /// `dir/name`, created with `dir` when missing, appended to when it is there; on Unix, only
    /// its owner reads them (the log names repositories).
    ///
    /// # Errors
    ///
    /// When `dir` or the file cannot be created or opened.
    pub fn open(dir: &Path, name: &str, max_bytes: u64, keep: usize) -> io::Result<Self> {
        create_private_dir(dir)?;
        let (file, written) = open_append(&dir.join(name))?;
        Ok(Self {
            dir: dir.to_owned(),
            name: name.to_owned(),
            max_bytes,
            keep,
            file,
            written,
        })
    }

    /// The file being written.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    fn aside(&self, n: usize) -> PathBuf {
        self.dir.join(format!("{}.{n}", self.name))
    }

    /// Sets the file aside and starts a new one. The file is moved first: when it cannot be (it
    /// was deleted, another program holds it), nothing set aside before is touched. Whatever
    /// fails, writing goes on: in a new file when one opens, else in the one held.
    fn roll(&mut self) {
        let _ = self.file.flush();
        let live = self.path();
        if self.keep == 0 {
            let _ = std::fs::remove_file(&live);
        } else {
            let rolling = self.dir.join(format!("{}.rolling", self.name));
            if std::fs::rename(&live, &rolling).is_ok() {
                let _ = std::fs::remove_file(self.aside(self.keep));
                for n in (1..self.keep).rev() {
                    let from = self.aside(n);
                    if from.exists() {
                        let _ = std::fs::rename(&from, self.aside(n + 1));
                    }
                }
                let _ = std::fs::rename(&rolling, self.aside(1));
            }
        }
        if let Ok((file, _)) = open_append(&live) {
            self.file = file;
        }
        // Counted from here: a file that could not be set aside grows by one more size at most
        // before it is tried again.
        self.written = 0;
    }
}

/// `dir`, created when missing: its owner's only, on Unix.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// `path`, opened to append to (created when missing, its owner's only on Unix), and its size.
fn open_append(path: &Path) -> io::Result<(File, u64)> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    let written = file.metadata()?.len();
    Ok((file, written))
}

impl Write for RollingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if self.written > 0 && self.written.saturating_add(len) > self.max_bytes {
            self.roll();
        }
        self.file.write_all(buf)?;
        self.written = self.written.saturating_add(len);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The name of a feed's sync round's span: [`Tally`] counts the requests made under it.
pub const FEED_SPAN: &str = "sync.feed";
/// The name of a request's span (`gargouille_source::http`), with its `status`.
pub const REQUEST_SPAN: &str = "http.request";

/// What a feed's sync round asked, counted as its requests' spans close.
#[derive(Debug, Default)]
struct Counts {
    feed: String,
    requests: u64,
    not_modified: u64,
}

/// A request's status, as its span recorded it.
#[derive(Debug, Default)]
struct Status(Option<u64>);

/// Reads a span's `feed` and `status` fields.
struct Fields<'a> {
    feed: Option<&'a mut String>,
    status: Option<&'a mut Option<u64>>,
}

impl tracing::field::Visit for Fields<'_> {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "status"
            && let Some(status) = self.status.as_deref_mut()
        {
            *status = Some(value);
        }
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        if let Ok(value) = u64::try_from(value) {
            self.record_u64(field, value);
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "feed"
            && let Some(feed) = self.feed.as_deref_mut()
        {
            value.clone_into(feed);
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "feed"
            && let Some(feed) = self.feed.as_deref_mut()
        {
            format!("{value:?}").trim_matches('"').clone_into(feed);
        }
    }
}

/// Counts the requests made during each feed's sync round (the [`REQUEST_SPAN`]s under its
/// [`FEED_SPAN`]), and the 304s among them; logs them at `debug` as the round ends, before its
/// span's own close says how long it took.
#[derive(Debug, Default)]
pub struct Tally;

impl<S> Layer<S> for Tally
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, cx: Context<'_, S>) {
        let Some(span) = cx.span(id) else { return };
        match attributes.metadata().name() {
            FEED_SPAN => {
                let mut counts = Counts::default();
                attributes.record(&mut Fields {
                    feed: Some(&mut counts.feed),
                    status: None,
                });
                span.extensions_mut().insert(counts);
            }
            REQUEST_SPAN => {
                let mut status = Status::default();
                attributes.record(&mut Fields {
                    feed: None,
                    status: Some(&mut status.0),
                });
                span.extensions_mut().insert(status);
            }
            _ => {}
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, cx: Context<'_, S>) {
        let Some(span) = cx.span(id) else { return };
        if span.name() != REQUEST_SPAN {
            return;
        }
        let mut extensions = span.extensions_mut();
        if let Some(status) = extensions.get_mut::<Status>() {
            values.record(&mut Fields {
                feed: None,
                status: Some(&mut status.0),
            });
        }
    }

    fn on_close(&self, id: Id, cx: Context<'_, S>) {
        let Some(span) = cx.span(&id) else { return };
        match span.name() {
            REQUEST_SPAN => {
                let status = span.extensions().get::<Status>().and_then(|status| status.0);
                let Some(feed) = span.scope().skip(1).find(|parent| parent.name() == FEED_SPAN) else {
                    return;
                };
                let mut extensions = feed.extensions_mut();
                if let Some(counts) = extensions.get_mut::<Counts>() {
                    counts.requests += 1;
                    if status == Some(304) {
                        counts.not_modified += 1;
                    }
                }
            }
            FEED_SPAN => {
                let counts = span.extensions_mut().remove::<Counts>().unwrap_or_default();
                drop(span);
                // No request seen: their spans are filtered out (`gargouille_source=debug` shows
                // them), and a count would say none were made.
                if counts.requests > 0 {
                    tracing::debug!(
                        target: "gargouille_engine::sync",
                        feed = counts.feed,
                        requests = counts.requests,
                        not_modified = counts.not_modified,
                        "feed requests"
                    );
                }
            }
            _ => {}
        }
    }
}

/// Where the logs go: `logs` in the platform's state folder.
#[must_use]
pub fn logs_dir(paths: &gargouille_platform::Paths) -> PathBuf {
    paths.state().join("logs")
}

/// Logs to stderr and to [`LOG_FILE`] in `logs` (when it can be opened), at the level
/// `RUST_LOG` says; returns the file written, if any. Call once, first.
pub fn init(logs: Option<&Path>) -> Option<PathBuf> {
    use std::io::IsTerminal as _;
    use tracing_subscriber::fmt::format::FmtSpan;
    use tracing_subscriber::prelude::*;

    #[expect(
        clippy::disallowed_methods,
        reason = "RUST_LOG, the log level, is the one setting read from the environment (docs/guidelines.md)"
    )]
    let spec = std::env::var("RUST_LOG").ok();
    let (filter, refused) = filter(spec.as_deref());
    let file = logs.and_then(|logs| match RollingFile::open(logs, LOG_FILE, MAX_BYTES, KEEP) {
        Ok(file) => Some(file),
        Err(error) => {
            eprintln!("cannot write the log file in {}: {error}", logs.display());
            None
        }
    });
    let path = file.as_ref().map(RollingFile::path);
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .with_span_events(FmtSpan::CLOSE);
    let file = file.map(|file| {
        tracing_subscriber::fmt::layer()
            .with_writer(std::sync::Mutex::new(file))
            .with_ansi(false)
            .with_span_events(FmtSpan::CLOSE)
    });
    tracing_subscriber::registry()
        .with(filter)
        .with(Tally)
        .with(stderr)
        .with(file)
        .init();
    if let Some(why) = refused {
        tracing::warn!("RUST_LOG is not read ({why}): logging at {DEFAULT_LEVEL}");
    }
    path
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::format::FmtSpan;
    use tracing_subscriber::prelude::*;

    use super::*;

    /// What is logged while `run` runs, through `filter`, with [`Tally`] and spans' closes.
    fn logged(filter: EnvFilter, run: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl Write for Sink {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::registry().with(filter).with(Tally).with(
            tracing_subscriber::fmt::layer()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .with_span_events(FmtSpan::CLOSE),
        );
        tracing::subscriber::with_default(subscriber, run);
        String::from_utf8(sink.0.lock().unwrap().clone()).unwrap()
    }

    fn levels() {
        tracing::info!(target: "gargouille_engine", "said at info");
        tracing::debug!(target: "gargouille_engine", "said at debug");
        tracing::debug!(target: "gargouille_store", "the store at debug");
    }

    #[test]
    fn without_rust_log_info_is_logged_and_debug_is_not() {
        let (filter, refused) = filter(None);
        assert_eq!(refused, None);
        let said = logged(filter, levels);
        assert!(said.contains("said at info"), "{said}");
        assert!(!said.contains("at debug"), "{said}");
    }

    #[test]
    fn rust_log_raises_the_level_of_what_it_names() {
        let said = logged(filter(Some("info,gargouille_engine=debug")).0, levels);
        assert!(said.contains("said at debug"), "{said}");
        assert!(!said.contains("the store at debug"), "only what it names: {said}");
        let said = logged(filter(Some("debug")).0, levels);
        assert!(said.contains("the store at debug"), "{said}");
    }

    #[test]
    fn a_rust_log_that_does_not_read_falls_back_to_info_and_says_why() {
        let (filter, refused) = filter(Some("gargouille_engine=loud"));
        assert!(refused.is_some());
        let said = logged(filter, levels);
        assert!(said.contains("said at info") && !said.contains("at debug"), "{said}");
        assert!(super::filter(Some("  ")).1.is_none(), "blank is none");
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gargouille-logs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_log_file_is_set_aside_at_its_size_and_only_the_last_few_are_kept() {
        let dir = temp_dir("roll");
        let mut file = RollingFile::open(&dir, "test.log", 20, 2).unwrap();
        for line in ["first line\n", "second line\n", "third line\n", "fourth line\n"] {
            file.write_all(line.as_bytes()).unwrap();
        }
        file.flush().unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        assert_eq!(read("test.log"), "fourth line\n", "a line is never split");
        assert_eq!(read("test.log.1"), "third line\n");
        assert_eq!(read("test.log.2"), "second line\n");
        assert!(!dir.join("test.log.3").exists(), "only two kept");
        let names = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(names, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_file_goes_on_from_where_the_last_run_left_it() {
        let dir = temp_dir("append");
        RollingFile::open(&dir, "test.log", 30, 2)
            .unwrap()
            .write_all(b"from before\n")
            .unwrap();
        let mut file = RollingFile::open(&dir, "test.log", 30, 2).unwrap();
        file.write_all(b"now\n").unwrap();
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), "from before\nnow\n");
        file.write_all(b"and something longer\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("test.log.1")).unwrap(),
            "from before\nnow\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file taken away while it is written (cleared by hand, held on Windows): nothing set
    /// aside before is lost, and writing goes on in a new file.
    #[test]
    fn a_log_file_taken_away_loses_nothing_set_aside_and_writing_goes_on() {
        let dir = temp_dir("taken");
        let mut file = RollingFile::open(&dir, "test.log", 20, 2).unwrap();
        std::fs::write(dir.join("test.log.1"), "kept one\n").unwrap();
        std::fs::write(dir.join("test.log.2"), "kept two\n").unwrap();
        file.write_all(b"first line\n").unwrap();
        std::fs::remove_file(file.path()).unwrap();
        // Past the size: it would be set aside, but it is gone.
        for line in ["past the size\n", "on\n"] {
            file.write_all(line.as_bytes()).unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        assert_eq!(read("test.log.1"), "kept one\n", "nothing set aside is lost");
        assert_eq!(read("test.log.2"), "kept two\n");
        assert_eq!(read("test.log"), "past the size\non\n", "writing goes on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only its owner reads the log (it names repositories).
    #[cfg(unix)]
    #[test]
    fn the_log_file_is_its_owners_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = temp_dir("mode");
        let file = RollingFile::open(&dir, "test.log", 20, 2).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file.path()), 0o600);
        assert_eq!(mode(&dir), 0o700);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_feed_round_counts_its_requests_and_304s_and_says_how_long_it_took() {
        let said = logged(filter(Some("debug")).0, || {
            let feed = tracing::debug_span!("sync.feed", feed = "inbox");
            let entered = feed.enter();
            for status in [200_u64, 304, 304] {
                let request =
                    tracing::debug_span!("http.request", path = "/notifications", status = tracing::field::Empty);
                request.record("status", status);
            }
            // Not a request of the round: outside it.
            drop(entered);
            drop(feed);
            let _alone = tracing::debug_span!("http.request", status = 200_u64);
        });
        assert!(
            said.contains("feed requests feed=\"inbox\" requests=3 not_modified=2")
                || said.contains("feed requests feed=inbox requests=3 not_modified=2"),
            "{said}"
        );
        assert!(
            said.contains("sync.feed") && said.contains("close time.busy="),
            "{said}"
        );
        assert!(
            said.contains("gargouille_engine::sync"),
            "filtered with the engine: {said}"
        );

        // The requests' spans filtered out: no count that would say none were made.
        let said = logged(filter(Some("info,gargouille_engine=debug")).0, || {
            let feed = tracing::debug_span!(target: "gargouille_engine::sync", "sync.feed", feed = "inbox");
            let entered = feed.enter();
            let _request = tracing::debug_span!(target: "gargouille_source::http", "http.request", status = 200_u64);
            drop(entered);
        });
        assert!(said.contains("sync.feed"), "{said}");
        assert!(!said.contains("feed requests"), "{said}");
    }
}
