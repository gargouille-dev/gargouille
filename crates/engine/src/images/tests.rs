//! The images read for the app's Markdown, against a fake connection and recorded answers: no
//! network, no real token.

use std::sync::Arc;

use futures::future::BoxFuture;
use gargouille_model::Timestamp;
use gargouille_source::http::{Fetch, Method, Request, Response, Transport};
use gargouille_source::replay::{Replay, ok, redirect, status};
use gargouille_source::{Account, Connector, FeedConfig, FeedState, Poll, PollReport, Result as SourceResult};

use super::{ImageFormat, ImageOutcome, Images, MAX_IMAGE, OTHER_FRESH_FOR, retry_after};

/// A PNG's first bytes: enough for an image to be taken for one.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-an-image";

fn png(content_type: Option<&str>) -> Response {
    Response {
        status: 200,
        headers: content_type
            .map(|value| ("content-type".to_owned(), value.to_owned()))
            .into_iter()
            .collect(),
        body: PNG.to_vec(),
    }
}

/// A connection on `git.example.com`, whose attachments are under `/files/`, read through
/// `token` (the transport with its token).
struct Forge {
    token: Arc<Replay>,
}

impl Connector for Forge {
    fn account(&self) -> BoxFuture<'_, SourceResult<Account>> {
        Box::pin(async { Err(gargouille_source::Error::Unsupported) })
    }

    fn poll<'a>(
        &'a self,
        _feed: &'a FeedConfig,
        _state: &'a FeedState,
        _report: &'a dyn PollReport,
    ) -> BoxFuture<'a, SourceResult<Poll>> {
        Box::pin(async { Err(gargouille_source::Error::Unsupported) })
    }

    fn attachment<'a>(&'a self, url: &'a str, max_body: usize) -> Option<BoxFuture<'a, SourceResult<Response>>> {
        // As a kind does: sent once polled, never when only asked whether it claims it.
        (gargouille_source::http::on_host(url, "git.example.com") && url.contains("/files/")).then(|| {
            let read: BoxFuture<'a, SourceResult<Response>> = Box::pin(async move {
                self.token
                    .send(Request::get(url).max_body(max_body).redirect_back())
                    .await
            });
            read
        })
    }
}

/// Any other host, without credentials, through `replay`; counts what it was asked.
#[derive(Default)]
struct Anywhere {
    replay: Replay,
}

impl Fetch for Anywhere {
    fn fetch(&self, request: Request) -> BoxFuture<'_, SourceResult<Response>> {
        self.replay.send(request)
    }
}

struct Fixture {
    dir: std::path::PathBuf,
    forge: Arc<Forge>,
    anywhere: Arc<Anywhere>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gargouille-images-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self {
            dir,
            forge: Arc::new(Forge {
                token: Arc::new(Replay::default()),
            }),
            anywhere: Arc::new(Anywhere::default()),
        }
    }

    fn images(&self) -> Images {
        Images::new(self.dir.clone(), Arc::clone(&self.anywhere) as Arc<dyn Fetch>)
    }

    fn connectors(&self) -> Vec<(String, Arc<dyn Connector>)> {
        vec![("forge".to_owned(), Arc::clone(&self.forge) as Arc<dyn Connector>)]
    }

    /// The image at `url` at `now`, asked for by the user.
    fn get(&self, images: &Images, url: &str, now: i64) -> Result<ImageFormat, String> {
        self.get_asked(images, url, true, now)
    }

    fn get_asked(&self, images: &Images, url: &str, asked: bool, now: i64) -> Result<ImageFormat, String> {
        match runtime().block_on(images.get(url, &self.connectors(), images.asking(), asked, Timestamp(now))) {
            Ok(ImageOutcome::Image(image)) => Ok(image.format),
            Ok(ImageOutcome::AskFirst) => Err("ask first".to_owned()),
            Err(refused) => Err(format!("{:?}: {}", refused.problem, refused.why)),
        }
    }

    fn kept_files(&self) -> usize {
        std::fs::read_dir(&self.dir).map_or(0, |entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().ends_with(".image"))
                .count()
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn an_attachment_goes_with_its_connections_token_and_nothing_else_does() {
    let fixture = Fixture::new("token");
    let images = fixture.images();
    fixture
        .forge
        .token
        .on(Method::Get, "/files/1/shot.png", png(Some("image/png")));
    // The same path on another host, and another path on the forge's host: no token.
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/files/1/shot.png", png(Some("image/png")))
        .on(Method::Get, "/logo.png", png(Some("image/png")));

    assert_eq!(
        fixture.get(&images, "https://git.example.com/files/1/shot.png", 0),
        Ok(ImageFormat::Png)
    );
    assert_eq!(
        fixture.get(&images, "https://git.example.com.evil.example/files/1/shot.png", 0),
        Ok(ImageFormat::Png)
    );
    assert_eq!(
        fixture.get(&images, "https://git.example.com/logo.png", 0),
        Ok(ImageFormat::Png)
    );

    let with_token = fixture.forge.token.sent();
    assert_eq!(with_token.len(), 1, "the attachment alone goes with the token");
    assert_eq!(with_token[0].path, "https://git.example.com/files/1/shot.png");
    assert_eq!(with_token[0].max_body, Some(MAX_IMAGE), "bounded");
    let without: Vec<String> = fixture
        .anywhere
        .replay
        .sent()
        .into_iter()
        .map(|sent| sent.path)
        .collect();
    assert_eq!(
        without,
        [
            "https://git.example.com.evil.example/files/1/shot.png",
            "https://git.example.com/logo.png"
        ]
    );
}

#[test]
fn a_redirect_away_from_the_connection_is_followed_without_its_token() {
    let fixture = Fixture::new("redirect");
    let images = fixture.images();
    let signed = "https://storage.example.net/signed/shot.png?sig=x";
    fixture
        .forge
        .token
        .on(Method::Get, "/files/2/shot.png", redirect(302, signed));
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/signed/shot.png?sig=x", png(Some("image/png")));

    assert_eq!(
        fixture.get(&images, "https://git.example.com/files/2/shot.png", 0),
        Ok(ImageFormat::Png)
    );
    assert_eq!(fixture.forge.token.sent().len(), 1);
    let followed = fixture.anywhere.replay.sent();
    assert_eq!(followed.len(), 1);
    assert_eq!(followed[0].path, signed, "followed without credentials");
}

#[test]
fn a_redirect_off_https_or_redirects_without_end_fail() {
    let fixture = Fixture::new("redirects");
    let images = fixture.images();
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/plain.png", redirect(302, "http://cdn.example/plain.png"));
    for hop in 0..=super::MAX_REDIRECTS {
        fixture.anywhere.replay.on(
            Method::Get,
            &format!("/hop/{hop}"),
            redirect(302, &format!("https://cdn.example/hop/{}", hop + 1)),
        );
    }

    assert!(fixture.get(&images, "https://cdn.example/plain.png", 0).is_err());
    assert!(fixture.get(&images, "https://cdn.example/hop/0", 0).is_err());
    assert_eq!(fixture.anywhere.replay.sent().len(), 1 + 1 + super::MAX_REDIRECTS);
}

#[test]
fn an_image_larger_than_the_cap_is_refused() {
    let fixture = Fixture::new("cap");
    let images = fixture.images();
    let mut large = png(Some("image/png"));
    large.body.resize(MAX_IMAGE + 1, 0);
    fixture.anywhere.replay.on(Method::Get, "/large.png", large);

    let refused = fixture.get(&images, "https://cdn.example/large.png", 0).unwrap_err();
    assert!(
        refused.contains("larger than") && refused.contains("TooLarge"),
        "{refused}"
    );
    let again = fixture.get(&images, "https://cdn.example/large.png", 1).unwrap_err();
    assert!(again.contains("TooLarge"), "not read again, why kept: {again}");
    assert_eq!(fixture.anywhere.replay.sent()[0].max_body, Some(MAX_IMAGE));
    assert_eq!(fixture.kept_files(), 0);
}

#[test]
fn what_is_no_image_the_app_draws_is_refused() {
    let fixture = Fixture::new("not-an-image");
    let images = fixture.images();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let answers = [
        (
            "/page.png",
            ok("<html>a sign-in page</html>", &[("content-type", "text/html")]),
        ),
        (
            "/badge.svg",
            ok(std::str::from_utf8(svg).unwrap(), &[("content-type", "image/svg+xml")]),
        ),
        (
            "/badge-bytes",
            ok(
                std::str::from_utf8(svg).unwrap(),
                &[("content-type", "application/octet-stream")],
            ),
        ),
        // A PNG's bytes, served as a page: refused by its header.
        ("/lying.png", png(Some("text/html; charset=utf-8"))),
        ("/text.png", ok("not a picture", &[("content-type", "image/png")])),
    ];
    for (path, answer) in answers {
        fixture.anywhere.replay.on(Method::Get, path, answer);
        let url = format!("https://cdn.example{path}");
        let refused = fixture.get(&images, &url, 0).unwrap_err();
        assert!(refused.contains("NotDrawn"), "{path}: {refused}");
    }
    assert_eq!(fixture.kept_files(), 0);
    // Without a type, or with a parameter, the bytes say.
    fixture.anywhere.replay.on(Method::Get, "/untyped", png(None));
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/typed", png(Some("Image/PNG; q=1")));
    assert_eq!(
        fixture.get(&images, "https://cdn.example/untyped", 0),
        Ok(ImageFormat::Png)
    );
    assert_eq!(
        fixture.get(&images, "https://cdn.example/typed", 0),
        Ok(ImageFormat::Png)
    );
}

#[test]
fn only_https_is_read() {
    let fixture = Fixture::new("https");
    let images = fixture.images();
    for url in [
        "http://cdn.example/a.png",
        "file:///etc/passwd",
        "data:image/png;base64,AAAA",
    ] {
        assert!(fixture.get(&images, url, 0).is_err(), "{url}");
    }
    assert_eq!(fixture.anywhere.replay.sent().len(), 0);
}

#[test]
fn an_image_kept_is_not_read_again_in_memory_nor_after_a_restart() {
    let fixture = Fixture::new("cache");
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/a.png", png(Some("image/png")));
    let images = fixture.images();
    assert_eq!(
        fixture.get(&images, "https://cdn.example/a.png", 0),
        Ok(ImageFormat::Png)
    );
    assert_eq!(
        fixture.get(&images, "https://cdn.example/a.png", 1),
        Ok(ImageFormat::Png)
    );
    assert_eq!(fixture.kept_files(), 1);

    let restarted = fixture.images();
    assert_eq!(
        fixture.get(&restarted, "https://cdn.example/a.png", 2),
        Ok(ImageFormat::Png)
    );
    assert_eq!(
        fixture.anywhere.replay.sent().len(),
        1,
        "read once: kept in memory, then on disk"
    );
}

#[test]
fn many_asking_together_read_it_once() {
    let fixture = Fixture::new("together");
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/a.png", png(Some("image/png")));
    let images = fixture.images();
    let connectors = fixture.connectors();
    let (first, second) = runtime().block_on(async {
        futures::join!(
            images.get(
                "https://cdn.example/a.png",
                &connectors,
                images.asking(),
                true,
                Timestamp(0)
            ),
            images.get(
                "https://cdn.example/a.png",
                &connectors,
                images.asking(),
                true,
                Timestamp(0)
            ),
        )
    });
    assert!(first.is_ok() && second.is_ok());
    assert_eq!(fixture.anywhere.replay.sent().len(), 1);
}

#[test]
fn a_failure_is_kept_briefly_then_asked_again() {
    let fixture = Fixture::new("failure");
    let images = fixture.images();
    fixture.anywhere.replay.on(Method::Get, "/gone.png", status(404)).on(
        Method::Get,
        "/gone.png",
        png(Some("image/png")),
    );

    assert!(fixture.get(&images, "https://cdn.example/gone.png", 0).is_err());
    assert!(
        fixture
            .get(&images, "https://cdn.example/gone.png", retry_after() - 1)
            .is_err(),
        "not asked again yet"
    );
    assert_eq!(fixture.anywhere.replay.sent().len(), 1);
    assert_eq!(
        fixture.get(&images, "https://cdn.example/gone.png", retry_after()),
        Ok(ImageFormat::Png),
        "asked again once the while is over"
    );
}

#[test]
fn unreachable_fails_and_names_no_url() {
    let fixture = Fixture::new("unreachable");
    let images = fixture.images();
    fixture
        .anywhere
        .replay
        .unreachable(Method::Get, "/private/owner-name.png", "offline");
    let refused = fixture
        .get(&images, "https://cdn.example/private/owner-name.png", 0)
        .unwrap_err();
    assert!(!refused.contains("owner-name"), "the URL is not repeated");
}

#[test]
fn what_is_kept_stays_within_its_bounds() {
    let fixture = Fixture::new("bounds");
    // Two files on disk (each with its header), two images in memory.
    let images = fixture.images().bounded(((PNG.len() + 16) * 2) as u64, PNG.len() * 2);
    for (index, name) in [(0, "/1.png"), (1, "/2.png"), (2, "/3.png")] {
        fixture.anywhere.replay.on(Method::Get, name, png(Some("image/png")));
        let url = format!("https://cdn.example{name}");
        assert_eq!(fixture.get(&images, &url, index), Ok(ImageFormat::Png));
        // Each its own modification time: the least recently used is clear.
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(fixture.kept_files(), 2, "the oldest left the disk");
    // The first left the memory and the disk: read again.
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/1.png", png(Some("image/png")));
    assert_eq!(
        fixture.get(&images, "https://cdn.example/1.png", 10),
        Ok(ImageFormat::Png)
    );
    // The third is still in memory: not read again.
    assert_eq!(
        fixture.get(&images, "https://cdn.example/3.png", 11),
        Ok(ImageFormat::Png)
    );
    assert_eq!(fixture.anywhere.replay.sent().len(), 4);
}

#[test]
fn a_formats_bytes_say_what_it_is() {
    assert_eq!(ImageFormat::of(PNG), Some(ImageFormat::Png));
    assert_eq!(ImageFormat::of(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageFormat::Jpeg));
    assert_eq!(ImageFormat::of(b"GIF89a...."), Some(ImageFormat::Gif));
    assert_eq!(ImageFormat::of(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageFormat::Webp));
    assert_eq!(ImageFormat::of(b"<svg"), None);
    assert_eq!(ImageFormat::of(b""), None);
}

#[test]
fn an_image_no_connection_claims_is_read_only_once_asked_an_attachment_always() {
    let fixture = Fixture::new("policy");
    let images = fixture.images();
    fixture
        .forge
        .token
        .on(Method::Get, "/files/1/shot.png", png(Some("image/png")));
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/p?d=secret", png(Some("image/png")));

    assert_eq!(
        fixture.get_asked(&images, "https://git.example.com/files/1/shot.png", false, 0),
        Ok(ImageFormat::Png),
        "an attachment, unasked"
    );
    // An agent's text naming a URL of its choosing: nothing is sent until the user asks.
    assert_eq!(
        fixture.get_asked(&images, "https://attacker.example/p?d=secret", false, 0),
        Err("ask first".to_owned())
    );
    assert_eq!(fixture.anywhere.replay.sent().len(), 0, "nothing sent unasked");
    assert_eq!(
        fixture.get_asked(&images, "https://attacker.example/p?d=secret", true, 1),
        Ok(ImageFormat::Png),
        "asked: read"
    );
    assert_eq!(
        fixture.get_asked(&images, "https://attacker.example/p?d=secret", false, 2),
        Ok(ImageFormat::Png),
        "asked once, shown from the cache after"
    );
    assert_eq!(fixture.anywhere.replay.sent().len(), 1);
}

#[test]
fn another_hosts_image_goes_stale_an_attachment_does_not() {
    let fixture = Fixture::new("stale");
    let images = fixture.images();
    fixture
        .forge
        .token
        .on(Method::Get, "/files/1/shot.png", png(Some("image/png")));
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/badge.png", png(Some("image/png")));
    let (attachment, badge) = (
        "https://git.example.com/files/1/shot.png",
        "https://ci.example/badge.png",
    );
    assert!(fixture.get(&images, attachment, 0).is_ok());
    assert!(fixture.get(&images, badge, 0).is_ok());

    // A day later, after a restart: the attachment from the disk, the badge asked again.
    let restarted = fixture.images();
    assert!(
        fixture
            .get_asked(&restarted, attachment, false, OTHER_FRESH_FOR + 1)
            .is_ok()
    );
    assert_eq!(
        fixture.get_asked(&restarted, badge, false, OTHER_FRESH_FOR + 1),
        Err("ask first".to_owned()),
        "stale: not read again unasked"
    );
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/badge.png", png(Some("image/png")));
    assert!(fixture.get(&restarted, badge, OTHER_FRESH_FOR + 1).is_ok());
    assert_eq!(fixture.forge.token.sent().len(), 1, "the attachment read once");
    assert_eq!(fixture.anywhere.replay.sent().len(), 2, "the badge read again");
}

#[test]
fn a_removed_connections_attachments_and_unfinished_writes_go_at_the_start() {
    let fixture = Fixture::new("tidy");
    let images = fixture.images();
    fixture
        .forge
        .token
        .on(Method::Get, "/files/1/shot.png", png(Some("image/png")));
    fixture
        .anywhere
        .replay
        .on(Method::Get, "/a.png", png(Some("image/png")));
    assert!(
        fixture
            .get(&images, "https://git.example.com/files/1/shot.png", 0)
            .is_ok()
    );
    assert!(fixture.get(&images, "https://cdn.example/a.png", 0).is_ok());
    assert_eq!(fixture.kept_files(), 2);
    let stray = fixture.dir.join("o-left.image.partial");
    std::fs::write(&stray, b"half").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&stray)
        .unwrap()
        .set_modified(old)
        .unwrap();

    // The connection still there: its attachment stays.
    runtime().block_on(fixture.images().tidy(vec!["forge".to_owned()]));
    assert_eq!(fixture.kept_files(), 2);
    assert!(!stray.exists(), "a write left long ago goes");
    // Removed: its attachment goes, the other image stays.
    runtime().block_on(fixture.images().tidy(Vec::new()));
    assert_eq!(fixture.kept_files(), 1);
    // Read again through its connection, never shown from elsewhere.
    fixture
        .forge
        .token
        .on(Method::Get, "/files/1/shot.png", png(Some("image/png")));
    assert!(
        fixture
            .get(&fixture.images(), "https://git.example.com/files/1/shot.png", 1)
            .is_ok()
    );
    assert_eq!(fixture.forge.token.sent().len(), 2);
}
