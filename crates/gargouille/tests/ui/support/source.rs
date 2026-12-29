//! The fake source: its items, the details it gives, the actions it records.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use gargouille_engine::Fetch;
use gargouille_model::{Action, FeedEntry, Item, ItemKey, ItemLink, ItemState, ItemType, Reason, Section, Timestamp};
use gargouille_source::http::{Request, Response};
use gargouille_source::{
    Account, ChangeRequest, ConnectionConfig, Connector, FeedConfig, FeedKind, FeedLimit, FeedState, Fetched,
    GitAccess, LoginCli, Poll, PollReport, Receipt, Scopes, Secrets, SourceKind, Target, TokenUse, Validator,
};

#[derive(Default)]
pub struct Fake {
    pub entries: Mutex<Vec<FeedEntry>>,
    pub done: Mutex<Vec<ItemKey>>,
    /// Where its repositories are, for Gargouille's git: a bare repository's `file://` URL.
    pub git_base: Mutex<Option<String>>,
    /// The pull requests opened through it, by repository.
    pub opened: Mutex<Vec<(String, ChangeRequest)>>,
    /// What connecting says when it fails; it connects when there is nothing.
    pub refuse: Mutex<Option<String>>,
    /// The details it gives every item; a fact about its base when unset.
    pub details: Mutex<Option<Vec<Section>>>,
    /// What every stack holds, as its details say it.
    pub stack: Mutex<Option<gargouille_model::Stack>>,
    /// While set, no change says it is in it: they left it, and it was not read since.
    pub unstacked: std::sync::atomic::AtomicBool,
    /// When set, the next poll reports its entries, then waits for it before it ends: a long
    /// first read, held half-way.
    pub held: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// When set, the next held poll first reports these as the whole feed, as a forge's
    /// notifications list items before reading them, then its entries once let go.
    pub listed: Mutex<Option<Vec<FeedEntry>>>,
    /// How many times details were read.
    pub details_read: AtomicU32,
    /// The actions it offers on every item; done only when unset.
    pub actions: Mutex<Option<Vec<Action>>>,
    /// The writes it was asked to perform, done included.
    pub performed: Mutex<Vec<Action>>,
    /// What a write other than done answers when it fails; it succeeds when there is nothing.
    pub refuse_writes: Mutex<Option<String>>,
    /// When set, the next details read waits for it.
    pub held_details: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// What reading details answers when it fails; it succeeds when there is nothing.
    pub refuse_details: Mutex<Option<String>>,
    /// What each board feed holds, by feed id; the other feeds hold `entries`.
    pub boards: Mutex<HashMap<String, Vec<FeedEntry>>>,
    /// The items a lookup by key finds.
    pub found: Mutex<Vec<Item>>,
    /// The keys looked up, in order.
    pub looked_up: Mutex<Vec<ItemKey>>,
    /// What a search finds, or why it fails; unsupported when unset.
    pub search: Mutex<Option<Result<Vec<Item>, String>>>,
    /// The texts searched, in order.
    pub searched: Mutex<Vec<String>>,
    /// What the next lookup by key fails with, once.
    pub refuse_lookup: Mutex<Option<String>>,
    /// When set, the next lookup by key waits for it: a slow read.
    pub held_lookup: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// The repositories it lists, for the clone picker.
    pub repositories: Mutex<Vec<String>>,
    /// The checks a live read answers while one runs; none read live when unset.
    pub live_checks: Mutex<Option<Vec<gargouille_model::Check>>>,
    /// How many times running checks were read live.
    pub live_read: AtomicU32,
    /// What a write links to (the comment it posted), when set.
    pub receipt_link: Mutex<Option<String>>,
    /// A change's changes, for its review; unsupported when unset.
    pub changes: Mutex<Option<gargouille_model::Changes>>,
    /// The ranges the changes were read over, in order.
    pub changes_read: Mutex<Vec<gargouille_model::ChangeRange>>,
    /// When set, the next read of the changes waits for it.
    pub held_changes: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// While set, reading changes fails.
    pub refuse_changes: std::sync::atomic::AtomicBool,
    /// When set, the next write other than done waits for it.
    pub held_write: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// People's pictures, by URL, as their hosts answer them; any other is not found.
    pub pictures: Mutex<HashMap<String, Vec<u8>>>,
    /// The files users attached, by URL: the connection's attachments, read through it.
    pub attachments: Mutex<HashMap<String, Vec<u8>>>,
    /// The pictures and the attachments asked for, by URL, in order.
    pub images_read: Mutex<Vec<String>>,
    /// Whom a people search finds (what follows an `@`).
    pub people: Mutex<Vec<gargouille_source::Person>>,
    /// The people searches asked, in order: their text.
    pub people_asked: Mutex<Vec<String>>,
    /// While set, a people search fails with it.
    pub people_error: Mutex<Option<String>>,
}

pub struct FakeKind(pub Arc<Fake>);

/// The fake's connector, with the read token it was given: `read-only` reads only (a classic
/// token without `repo`), `fine-grained` does not list its scopes, any other can write.
pub struct FakeConnector(pub Arc<Fake>, pub Option<String>);

impl SourceKind for FakeKind {
    fn identity(&self) -> gargouille_model::SourceIdentity {
        gargouille_model::SourceIdentity {
            id: "fake",
            name: "Fake",
            mark: b"<svg/>",
            color_light: 0,
            color_dark: 0,
            reactions: &[],
        }
    }

    fn id(&self) -> &'static str {
        "fake"
    }

    fn person(&self, login: &str) -> Option<gargouille_source::Person> {
        Some(gargouille_source::Person {
            handle: login.to_owned(),
            shown: Some(login.to_owned()),
            mention: format!("@{login}"),
            name: None,
            avatar: None,
        })
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        &[
            FeedKind {
                id: "notifications",
                label: "Notifications",
                board: false,
                event: true,
                experimental: None,
            },
            FeedKind {
                id: "board",
                label: "A board",
                board: true,
                event: false,
                experimental: None,
            },
        ]
    }

    fn feed_options(&self, _: &str) -> &'static [&'static str] {
        &["days"]
    }

    fn reads_without_account(&self) -> bool {
        true
    }

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        if let Some(refused) = self.0.refuse.lock().unwrap().clone() {
            return Err(gargouille_source::Error::Other(refused));
        }
        Ok(Arc::new(FakeConnector(
            Arc::clone(&self.0),
            secrets.token(&connection.id, TokenUse::Read),
        )))
    }

    fn writes(&self) -> bool {
        true
    }

    /// `fake-cli token <host>`.
    fn login_cli(&self, url: &str) -> Option<LoginCli> {
        let host = url.strip_prefix("https://")?.split('/').next()?;
        Some(LoginCli {
            program: "fake-cli",
            token_args: vec!["token".into(), host.into()],
        })
    }

    fn git_access(&self, _: &ConnectionConfig) -> Option<GitAccess> {
        self.0.git_base.lock().unwrap().clone().map(|base_url| GitAccess {
            base_url,
            username: "x-access-token",
            change_refs: "refs/pull",
        })
    }

    /// `https://example.com/acme/widget/pull/<n>`, and what GitHub's links have after the number,
    /// or `#note_<id>` as GitLab's have.
    fn parse_link(&self, text: &str) -> Option<ItemLink> {
        let url = text.trim();
        if let Some(number) = url.strip_prefix("https://example.com/acme/widget/stack/") {
            return Some(ItemLink {
                key: ItemKey::stack("fake", "example.com", "acme/widget", number.parse().ok()?),
                target: None,
                url: url.to_owned(),
            });
        }
        let tail = url.strip_prefix("https://example.com/acme/widget/pull/")?;
        let number = tail.split(['/', '?', '#']).next()?;
        let as_written = if tail.contains("#note_") {
            gargouille_gitlab::GitLab.parse_link(&format!("https://gitlab.com/acme/widget/-/merge_requests/{tail}"))
        } else {
            gargouille_github::GitHub.parse_link(&format!("https://github.com/acme/widget/pull/{tail}"))
        };
        Some(ItemLink {
            key: key(number.parse().ok()?),
            target: as_written?.target,
            url: url.to_owned(),
        })
    }

    fn may_be_on_code(&self, link: &ItemLink) -> bool {
        link.url.contains("#note_")
    }

    fn file_anchor(&self, path: &str) -> Option<String> {
        gargouille_github::GitHub.file_anchor(path)
    }

    /// Its links, and `#<n>` in a text about one of its items: pull request `n`.
    fn find_references(
        &self,
        text: &str,
        context: &gargouille_source::ReferenceContext,
    ) -> Vec<gargouille_source::Found> {
        let mut found = gargouille_source::linked_items(self, text);
        if context.home_of(self.id()).is_some() {
            for (start, _) in text.match_indices('#') {
                let digits = text[start + 1..].bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 && gargouille_source::starts_reference(text, start) {
                    let end = start + 1 + digits;
                    if let Ok(number) = text[start + 1..end].parse() {
                        found.push(gargouille_source::Found {
                            range: start..end,
                            candidates: vec![key(number)],
                        });
                    }
                }
            }
        }
        found
    }
}

impl Connector for FakeConnector {
    fn attachment<'a>(
        &'a self,
        url: &'a str,
        _max_body: usize,
    ) -> Option<BoxFuture<'a, gargouille_source::Result<Response>>> {
        let body = self.0.attachments.lock().unwrap().get(url).cloned()?;
        let (fake, url) = (Arc::clone(&self.0), url.to_owned());
        Some(Box::pin(async move {
            fake.images_read.lock().unwrap().push(url);
            Ok(Response {
                status: 200,
                headers: Vec::new(),
                body,
            })
        }))
    }

    fn people<'a>(
        &'a self,
        _item: &'a ItemKey,
        text: &'a str,
    ) -> BoxFuture<'a, gargouille_source::Result<Vec<gargouille_source::Person>>> {
        self.0.people_asked.lock().unwrap().push(text.to_owned());
        let found = self.0.people.lock().unwrap().clone();
        let error = self.0.people_error.lock().unwrap().clone();
        Box::pin(async move { error.map_or(Ok(found), |error| Err(gargouille_source::Error::Other(error))) })
    }

    fn account(&self) -> BoxFuture<'_, gargouille_source::Result<Account>> {
        let (scopes, missing_to_write) = match self.1.as_deref() {
            Some("read-only") => (Scopes::Listed(vec!["notifications".into()]), vec!["repo".into()]),
            Some("fine-grained") => (Scopes::FineGrained, Vec::new()),
            Some("public-repo") => (Scopes::Listed(vec!["public_repo".into()]), Vec::new()),
            _ => (Scopes::Listed(vec!["repo".into()]), Vec::new()),
        };
        let missing_to_read = match self.1.as_deref() {
            Some("public-repo") => vec!["notifications".into()],
            _ => Vec::new(),
        };
        let cannot_read = match self.1.as_deref() {
            Some("fine-grained") => vec![FeedLimit {
                feed: "notifications".into(),
                why: "Notifications need a classic token".into(),
            }],
            _ => Vec::new(),
        };
        Box::pin(async move {
            Ok(Account {
                login: "octo-dev".into(),
                cannot_read,
                scopes,
                missing_to_read,
                missing_to_write,
            })
        })
    }

    fn poll<'a>(
        &'a self,
        feed: &'a FeedConfig,
        state: &'a FeedState,
        report: &'a dyn PollReport,
    ) -> BoxFuture<'a, gargouille_source::Result<Poll>> {
        let board = self.0.boards.lock().unwrap().get(&feed.id).cloned();
        let entries = board.unwrap_or_else(|| self.0.entries.lock().unwrap().clone());
        let held = self.0.held.lock().unwrap().take();
        let listed = held.as_ref().and_then(|_| self.0.listed.lock().unwrap().take());
        let state = state.clone();
        Box::pin(async move {
            if let Some(held) = held {
                let total = u32::try_from(entries.len()).unwrap();
                let read = listed.is_some();
                report.entries(listed.unwrap_or_else(|| entries.clone()), true).await;
                report.progress(0, total);
                let _ = held.await;
                if read {
                    report.entries(entries.clone(), false).await;
                }
                report.progress(total, total);
            }
            Ok(Poll {
                entries,
                unchanged: false,
                complete: true,
                state,
                next_poll_after: None,
                quota: None,
            })
        })
    }

    fn details<'a>(
        &'a self,
        key: &'a ItemKey,
        _: Option<&'a Validator>,
    ) -> BoxFuture<'a, gargouille_source::Result<Fetched<Vec<Section>>>> {
        self.0.details_read.fetch_add(1, Ordering::SeqCst);
        let held = self.0.held_details.lock().unwrap().take();
        let refused = self.0.refuse_details.lock().unwrap().clone();
        let value = self.0.details.lock().unwrap().clone().unwrap_or_else(|| {
            vec![Section::Facts(vec![gargouille_model::Fact {
                label: "base".into(),
                value: "main".into(),
                branch: Some(gargouille_model::Branch::Base),
            }])]
        });
        let stack = self.0.stack.lock().unwrap().clone();
        let mut value = value;
        if let Some(stack) = stack {
            let place = stack.changes.iter().position(|change| change.key == *key);
            if matches!(key.item(), gargouille_model::ItemRef::Stack(_)) {
                value = vec![Section::Stack(stack)];
            } else if let Some(place) = place.filter(|_| !self.0.unstacked.load(Ordering::SeqCst)) {
                value.push(Section::InStack(gargouille_model::StackPlace {
                    stack: ItemKey::stack("fake", "example.com", "acme/widget", 56),
                    position: u32::try_from(place + 1).unwrap(),
                    size: stack.progress().changes,
                }));
            }
        }
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            if let Some(refused) = refused {
                return Err(gargouille_source::Error::Other(refused));
            }
            Ok(Fetched::Fresh { value, validator: None })
        })
    }

    fn live(&self, _: &ItemKey, sections: &[Section]) -> Option<gargouille_source::LiveSpec> {
        let running = sections.iter().any(|section| {
            matches!(section, Section::Checks(checks)
                if checks.iter().any(|check| check.status != gargouille_model::CheckStatus::Completed))
        });
        (running && self.0.live_checks.lock().unwrap().is_some()).then_some(gargouille_source::LiveSpec {
            every: Duration::from_millis(50),
        })
    }

    fn live_checks<'a>(
        &'a self,
        _: &'a ItemKey,
        _: &'a [gargouille_model::Check],
        _: Option<&'a Validator>,
    ) -> BoxFuture<'a, gargouille_source::Result<Fetched<Vec<gargouille_model::Check>>>> {
        self.0.live_read.fetch_add(1, Ordering::SeqCst);
        let checks = self.0.live_checks.lock().unwrap().clone();
        Box::pin(
            async move { Ok(checks.map_or(Fetched::Unchanged, |value| Fetched::Fresh { value, validator: None })) },
        )
    }

    fn changes<'a>(
        &'a self,
        _: &'a ItemKey,
        range: &'a gargouille_model::ChangeRange,
    ) -> BoxFuture<'a, gargouille_source::Result<gargouille_model::Changes>> {
        self.0.changes_read.lock().unwrap().push(range.clone());
        let refused = self.0.refuse_changes.load(Ordering::SeqCst);
        let changes = self.0.changes.lock().unwrap().clone();
        let held = self.0.held_changes.lock().unwrap().take();
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            if refused {
                return Err(gargouille_source::Error::Other("the forge is down".into()));
            }
            let changes = changes.ok_or(gargouille_source::Error::Unsupported)?;
            // A commit the change no longer has, as the forges answer.
            if let gargouille_model::ChangeRange::Commits { first, last } = range
                && ![first, last]
                    .iter()
                    .all(|sha| changes.commits.iter().any(|commit| commit.sha == **sha))
            {
                return Err(gargouille_source::Error::NotFound);
            }
            Ok(changes)
        })
    }

    fn actions(&self, item: &Item, _: &[Section]) -> Vec<Action> {
        // Nothing is done to a stack itself, as at GitHub.
        if item.item_type == ItemType::Stack {
            return Vec::new();
        }
        self.0
            .actions
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| vec![Action::MarkDone])
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        action: &'a Action,
    ) -> BoxFuture<'a, gargouille_source::Result<Receipt>> {
        self.0.performed.lock().unwrap().push(action.clone());
        if *action == Action::MarkDone {
            self.0.done.lock().unwrap().push(target.key.clone());
        } else if let Some(refused) = self.0.refuse_writes.lock().unwrap().clone() {
            return Box::pin(async { Err(gargouille_source::Error::Other(refused)) });
        }
        let link = self.0.receipt_link.lock().unwrap().clone();
        let held = self.0.held_write.lock().unwrap().take();
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            Ok(Receipt {
                link,
                ..Receipt::default()
            })
        })
    }

    fn lookup<'a>(
        &'a self,
        query: &'a gargouille_source::Lookup,
    ) -> BoxFuture<'a, gargouille_source::Result<Vec<Item>>> {
        let key = match query {
            gargouille_source::Lookup::Reference(key) => {
                if let Some(why) = self.0.refuse_lookup.lock().unwrap().take() {
                    self.0.looked_up.lock().unwrap().push(key.clone());
                    return Box::pin(async move { Err(gargouille_source::Error::Other(why)) });
                }
                key
            }
            gargouille_source::Lookup::Search(text) => {
                self.0.searched.lock().unwrap().push(text.clone());
                let answer = self.0.search.lock().unwrap().clone();
                return Box::pin(async move {
                    match answer {
                        Some(Ok(items)) => Ok(items),
                        Some(Err(why)) => Err(gargouille_source::Error::Other(why)),
                        None => Err(gargouille_source::Error::Unsupported),
                    }
                });
            }
        };
        self.0.looked_up.lock().unwrap().push(key.clone());
        let found = self
            .0
            .found
            .lock()
            .unwrap()
            .iter()
            // A number a text names may be a stack's, as at GitHub.
            .filter(|item| {
                let number = |key: &ItemKey| key.to_string().replace(['#', '!', '^'], "/");
                item.key == *key || item.item_type == ItemType::Stack && number(&item.key) == number(key)
            })
            .cloned()
            .collect();
        let held = self.0.held_lookup.lock().unwrap().take();
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            Ok(found)
        })
    }

    fn repositories(&self) -> BoxFuture<'_, gargouille_source::Result<Vec<gargouille_source::Repository>>> {
        let listed = self.0.repositories.lock().unwrap().clone();
        Box::pin(async move {
            Ok(listed
                .into_iter()
                .map(|path| gargouille_source::Repository {
                    clone_url: format!("https://example.com/{path}.git"),
                    path,
                    default_branch: Some("main".into()),
                })
                .collect())
        })
    }

    /// Pull request 33.
    fn open_change<'a>(
        &'a self,
        repository: &'a str,
        change: &'a ChangeRequest,
    ) -> BoxFuture<'a, gargouille_source::Result<Item>> {
        self.0
            .opened
            .lock()
            .unwrap()
            .push((repository.to_owned(), change.clone()));
        Box::pin(async { Ok(entry(33, Reason::Author).item) })
    }
}

/// The hosts of people's pictures: the fake's pictures (without credentials: a [`Fetch`] has
/// none); no network.
pub struct FakePictures(pub Arc<Fake>);

impl Fetch for FakePictures {
    fn fetch(&self, request: Request) -> BoxFuture<'_, gargouille_source::Result<Response>> {
        self.0.images_read.lock().unwrap().push(request.path.clone());
        let picture = self.0.pictures.lock().unwrap().get(&request.path).cloned();
        Box::pin(async move {
            Ok(match picture {
                Some(body) => Response {
                    status: 200,
                    headers: Vec::new(),
                    body,
                },
                None => Response {
                    status: 404,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
            })
        })
    }
}

/// A 2×2 PNG, red: a person's picture.
pub const PICTURE: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49,
    0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x38, 0xa1, 0xa1, 0xf1, 0x1f, 0x84, 0x19, 0x60, 0x0c, 0x00, 0x4a, 0x04, 0x08,
    0x5d, 0x1c, 0x87, 0x47, 0x44, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

pub fn key(number: u64) -> ItemKey {
    ItemKey::change("fake", "example.com", "acme/widget", number)
}

pub fn entry(number: u64, reason: Reason) -> FeedEntry {
    FeedEntry {
        item: Item {
            key: key(number),
            connection: "fake".into(),
            item_type: ItemType::PullRequest,
            title: format!("Change {number}"),
            state: ItemState::Open,
            url: format!("https://example.com/acme/widget/pull/{number}"),
            author: Some("someone".into()),
            author_is_bot: false,
            created_at: None,
            updated_at: Timestamp(1000 + i64::try_from(number).unwrap()),
            labels: Vec::new(),
            stack: None,
            ext: None,
            author_avatar: None,
        },
        thread: Some(format!("thread-{number}")),
        reason: Some(reason),
        unread: true,
        position: None,
        board_status: None,
        board_color: None,
        keep_stored_item: false,
    }
}

pub const SOURCES: &str = r#"
version = 1

[[connection]]
id = "fake"
kind = "fake"
url = "https://example.com"
auth = "none"

[[feed]]
id = "inbox"
connection = "fake"
kind = "notifications"
"#;

/// A new item that needs the user, for `fake`'s next read: updated after the engine started.
pub fn fresh_entry(fake: &Fake, number: u64) {
    let mut fresh = entry(number, Reason::ReviewRequested);
    fresh.item.updated_at = Timestamp(Timestamp::now().0 + 60_000);
    fake.entries.lock().unwrap().push(fresh);
}

/// The notifications feed and a board, read through one connection.
pub const SOURCES_WITH_BOARD: &str = r#"
version = 1

[[connection]]
id = "fake"
kind = "fake"
url = "https://example.com"
auth = "none"

[[feed]]
id = "inbox"
connection = "fake"
kind = "notifications"

[[feed]]
id = "roadmap"
connection = "fake"
kind = "board"
name = "Roadmap"
"#;

/// `number` as a card of the board, in column `status` (none: not placed), at `position`.
pub fn card(number: u64, status: Option<&str>, position: u32) -> FeedEntry {
    FeedEntry {
        position: Some(position),
        board_status: status.map(str::to_owned),
        board_color: status.map(|_| "green".to_owned()),
        reason: Some(Reason::Watching),
        thread: None,
        unread: false,
        ..entry(number, Reason::Watching)
    }
}

/// A fake source with reviews asked (1, and 3 a draft), a change of the user's (2), a mention
/// (4), and a board of four cards (10 to 13), one of them not placed.
pub fn views_fake() -> Arc<Fake> {
    let fake = Arc::new(Fake::default());
    let mut draft = entry(3, Reason::ReviewRequested);
    draft.item.state = ItemState::Draft;
    *fake.entries.lock().unwrap() = vec![
        entry(1, Reason::ReviewRequested),
        entry(2, Reason::Author),
        draft,
        entry(4, Reason::Mention),
    ];
    fake.boards.lock().unwrap().insert(
        "roadmap".into(),
        vec![
            card(10, Some("Up next"), 0),
            card(11, Some("Shipped"), 1),
            card(12, None, 2),
            card(13, Some("Up next"), 3),
        ],
    );
    fake
}
