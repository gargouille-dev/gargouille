//! The engine against a fake source kind: scripted polls, recorded writes.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use gargouille_model::agent::StartOptions;
use gargouille_model::{
    Action, Care, FeedEntry, Item, ItemKey, ItemLink, ItemState, ItemType, LinkTarget, Reason, Section, Timestamp,
};
use gargouille_source::{
    Account, ConnectionConfig, Connector, Error as SourceError, FeedConfig, FeedKind, FeedLimit, FeedState, Fetched,
    Poll, PollReport, Receipt, Scopes, Secrets, SourceKind, Target, TokenUse,
};

use crate::{AgentsConfig, Engine, EngineOptions, Error, InboxQuery, Origin, SourcesConfig, TokenStore};

// ----- a fake source kind -----

#[derive(Default)]
pub(crate) struct Script {
    polls: Mutex<VecDeque<Result<Poll, SourceError>>>,
    performed: Mutex<Vec<(ItemKey, Action)>>,
    tokens_seen: Mutex<Option<String>>,
    /// The token each write was performed with.
    written_with: Mutex<Vec<Option<String>>>,
    /// The feeds its account says it cannot read.
    cannot_read: Mutex<Vec<FeedLimit>>,
    follow_up: Mutex<Option<Action>>,
    threads: Mutex<Vec<Option<String>>>,
    /// The state each poll was given.
    states: Mutex<Vec<FeedState>>,
    /// A poll told in parts, taken by the next poll before `polls`.
    staged: Mutex<Option<Staged>>,
    /// A poll reporting these parts (entries, complete), then ending with the outcome; taken by
    /// the next poll before `polls`.
    reported: Mutex<Option<Reported>>,
    /// What each feed's polls return, by feed, taken before `polls`.
    by_feed: Mutex<std::collections::HashMap<String, VecDeque<Result<Poll, SourceError>>>>,
    /// What `reads_in_background` answers for any item: `false` keeps details out of the
    /// background.
    in_background: Mutex<bool>,
    /// The next answers to a details read, in order; then the same sections, always fresh.
    details: Mutex<VecDeque<Result<Fetched<Vec<Section>>, SourceError>>>,
    /// Each details read: the item, the validator it was given.
    details_read: Mutex<Vec<(ItemKey, Option<String>)>>,
    /// Held by the next details read until it is sent to (or dropped).
    details_gate: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// What the next write performed fails with.
    perform_error: Mutex<Option<SourceError>>,
    /// Held by the next write performed until it is sent to (or dropped).
    perform_gate: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// The sections every details read answers once `details` is empty; a fact (`base: main`) when
    /// `None`.
    details_always: Mutex<Option<Vec<Section>>>,
    /// Details are never answered.
    details_hang: Mutex<bool>,
    /// The items a lookup by key finds.
    found: Mutex<Vec<Item>>,
    /// The keys looked up, in order.
    looked_up: Mutex<Vec<ItemKey>>,
    /// The connection each lookup went through, in order.
    looked_up_by: Mutex<Vec<String>>,
    /// What the next lookup fails with.
    lookup_error: Mutex<Option<SourceError>>,
    /// The next answers to an item read again (`Connector::item`), in order; then unchanged.
    items: Mutex<VecDeque<Result<Fetched<Item>, SourceError>>>,
    /// Each item read again: the item, the validator it was given.
    items_read: Mutex<Vec<(ItemKey, Option<String>)>>,
    /// Held by the next item read again until it is sent to (or dropped).
    items_gate: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// What a search at the source finds (`Lookup::Search`).
    search_found: Mutex<Vec<Item>>,
    /// The searches asked of the source, in order.
    searched: Mutex<Vec<String>>,
    /// Whom a people search finds.
    people_found: Mutex<Vec<gargouille_source::Person>>,
    /// The people searches asked of the source, in order: the item, the text.
    people_asked: Mutex<Vec<(ItemKey, String)>>,
    /// What the next people search fails with.
    people_error: Mutex<Option<SourceError>>,
    /// Held by the next people search, once asked, until it is sent to (or dropped).
    people_gate: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
    /// The connections that cannot connect.
    refused: Mutex<Vec<String>>,
    /// What `live` answers when the item has a running check: re-read that often.
    live_every: Mutex<Option<Duration>>,
    /// The next answers to a live read of the checks, in order; then unchanged.
    live_checks: Mutex<VecDeque<Result<Fetched<Vec<gargouille_model::Check>>, SourceError>>>,
    /// Each live read: the item, the validator it was given.
    live_read: Mutex<Vec<(ItemKey, Option<String>)>>,
    /// What the connector offers to do on any item; `MarkDone` alone when `None`.
    actions: Mutex<Option<Vec<Action>>>,
    /// What a read of changes answers: unsupported when `None`.
    changes: Mutex<Option<gargouille_model::Changes>>,
    /// Each read of changes: the item, the range.
    changes_read: Mutex<Vec<(ItemKey, gargouille_model::ChangeRange)>>,
    /// What the hosts of people's pictures answer (read without credentials).
    pictures: Arc<gargouille_source::replay::Replay>,
    /// What the connection's own host (`example.com`) answers for a picture: read with its token.
    own_pictures: WithToken,
}

/// Reaches the hosts of people's pictures: their recorded answers, whatever the host (without
/// credentials: a [`gargouille_source::http::Fetch`] has none).
struct Pictures(Arc<gargouille_source::replay::Replay>);

impl gargouille_source::http::Fetch for Pictures {
    fn fetch(
        &self,
        request: gargouille_source::http::Request,
    ) -> BoxFuture<'_, gargouille_source::Result<gargouille_source::http::Response>> {
        gargouille_source::http::Transport::send(self.0.as_ref(), request)
    }
}

/// The connection's transport: every request with its token (a marker in tests).
#[derive(Default)]
struct WithToken(gargouille_source::replay::Replay);

/// The marker [`WithToken`] sends as the connection's token.
const TOKEN_MARKER: &str = "Bearer connection-token";

impl gargouille_source::http::Transport for WithToken {
    fn send(
        &self,
        request: gargouille_source::http::Request,
    ) -> BoxFuture<'_, gargouille_source::Result<gargouille_source::http::Response>> {
        gargouille_source::http::Transport::send(&self.0, request.header("authorization", TOKEN_MARKER))
    }
}

/// No network: what an engine whose tests show no picture reaches them with.
struct Offline;

impl gargouille_source::http::Fetch for Offline {
    fn fetch(
        &self,
        _request: gargouille_source::http::Request,
    ) -> BoxFuture<'_, gargouille_source::Result<gargouille_source::http::Response>> {
        Box::pin(async { Err(SourceError::Unreachable("no network in tests".to_owned())) })
    }
}

/// What a poll reports (each part's entries, and whether they are the whole feed), then its
/// outcome.
type Reported = (Vec<(Vec<FeedEntry>, bool)>, Result<Poll, SourceError>);

/// A poll that reports its listing, waits for `gate`, reports what it read, then ends with
/// `outcome`: a first read of many subjects, held half-way.
struct Staged {
    listed: Vec<FeedEntry>,
    gate: futures::channel::oneshot::Receiver<()>,
    read: Vec<FeedEntry>,
    outcome: Result<Poll, SourceError>,
}

pub(crate) struct FakeKind(pub(crate) Arc<Script>);
/// The fake's connector, with the read and write tokens it was connected with, and its
/// connection's id.
struct FakeConnector(Arc<Script>, Option<String>, Option<String>, String);

impl SourceKind for FakeKind {
    fn person(&self, login: &str) -> Option<gargouille_source::Person> {
        Some(gargouille_source::Person {
            handle: login.to_owned(),
            shown: Some(login.to_owned()),
            mention: format!("@{login}"),
            name: None,
            avatar: None,
        })
    }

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

    /// Those of item 9 only.
    fn may_be_on_code(&self, link: &ItemLink) -> bool {
        link.key == ItemKey::change("fake", "example.com", "acme/widget", 9)
    }

    fn file_anchor(&self, path: &str) -> Option<String> {
        Some(format!("anchor of {path}"))
    }

    /// `https://example.com/<owner>/<repo>/pull/<n>`, with anything after the number: a comment
    /// there (`#comment-<n>`).
    fn parse_link(&self, text: &str) -> Option<ItemLink> {
        let url = text.trim();
        let rest = url.strip_prefix("https://example.com/")?;
        let mut parts = rest.split(['/', '#', '?']);
        let (owner, repo, kind, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let number = number.parse().ok()?;
        let path = format!("{owner}/{repo}");
        let key = match kind {
            "pull" => ItemKey::change("fake", "example.com", &path, number),
            "stack" => ItemKey::stack("fake", "example.com", &path, number),
            _ => return None,
        };
        Some(ItemLink {
            key,
            target: url
                .split_once("#comment-")
                .map(|(_, id)| LinkTarget::Comment(id.to_owned())),
            url: url.to_owned(),
        })
    }

    /// Its links, and `acme/widget#<n>`: an issue, a pull request or a stack, in that order.
    fn find_references(&self, text: &str, _: &gargouille_source::ReferenceContext) -> Vec<gargouille_source::Found> {
        let mut found = gargouille_source::linked_items(self, text);
        for (at, name) in text.match_indices("acme/widget#") {
            let digits: String = text[at + name.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            let Ok(number) = digits.parse() else { continue };
            found.push(gargouille_source::Found {
                range: at..at + name.len() + digits.len(),
                candidates: vec![
                    issue(number),
                    key(number),
                    ItemKey::stack("fake", "example.com", "acme/widget", number),
                ],
            });
        }
        found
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
                id: "search",
                label: "A search",
                board: false,
                event: false,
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

    fn connect(
        &self,
        connection: &ConnectionConfig,
        secrets: &dyn Secrets,
    ) -> gargouille_source::Result<Arc<dyn Connector>> {
        let (read, write) = (
            secrets.token(&connection.id, TokenUse::Read),
            secrets.token(&connection.id, TokenUse::Write),
        );
        if self.0.refused.lock().unwrap().contains(&connection.id) {
            return Err(SourceError::Unauthorized("refused".into()));
        }
        self.0.tokens_seen.lock().unwrap().clone_from(&read);
        Ok(Arc::new(FakeConnector(
            Arc::clone(&self.0),
            read,
            write,
            connection.id.clone(),
        )))
    }
}

impl Connector for FakeConnector {
    fn picture<'a>(
        &'a self,
        url: &'a str,
        etag: Option<&'a str>,
    ) -> Option<BoxFuture<'a, gargouille_source::Result<gargouille_source::http::Response>>> {
        gargouille_source::http::picture(&self.0.own_pictures, "example.com", url, etag)
    }

    fn account(&self) -> BoxFuture<'_, gargouille_source::Result<Account>> {
        // Its read token says which: `write-token` can act, any other only reads.
        let token = self.1.clone().unwrap_or_default();
        let cannot_read = self.0.cannot_read.lock().unwrap().clone();
        Box::pin(async move {
            Ok(Account {
                login: "me".into(),
                cannot_read,
                missing_to_read: Vec::new(),
                missing_to_write: if token == "write-token" {
                    Vec::new()
                } else {
                    vec!["write".into()]
                },
                scopes: Scopes::Listed(vec![token]),
            })
        })
    }

    fn poll<'a>(
        &'a self,
        feed: &'a FeedConfig,
        state: &'a FeedState,
        report: &'a dyn PollReport,
    ) -> BoxFuture<'a, gargouille_source::Result<Poll>> {
        let own = self
            .0
            .by_feed
            .lock()
            .unwrap()
            .get_mut(&feed.id)
            .and_then(VecDeque::pop_front);
        if let Some(own) = own {
            return Box::pin(async move { own });
        }
        if let Some(staged) = self.0.staged.lock().unwrap().take() {
            return Box::pin(async move {
                let total = u32::try_from(staged.listed.len()).unwrap();
                report.entries(staged.listed, true).await;
                report.progress(0, total);
                let _ = staged.gate.await;
                report.entries(staged.read, false).await;
                report.progress(total, total);
                staged.outcome
            });
        }
        if let Some((parts, outcome)) = self.0.reported.lock().unwrap().take() {
            return Box::pin(async move {
                for (entries, complete) in parts {
                    report.entries(entries, complete).await;
                }
                outcome
            });
        }
        let next = self.0.polls.lock().unwrap().pop_front();
        self.0.states.lock().unwrap().push(state.clone());
        let state = state.clone();
        Box::pin(async move { next.unwrap_or_else(|| Ok(unchanged(state))) })
    }

    fn actions(&self, _item: &Item, _sections: &[gargouille_model::Section]) -> Vec<Action> {
        self.0
            .actions
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| vec![Action::MarkDone])
    }

    fn people<'a>(
        &'a self,
        item: &'a ItemKey,
        text: &'a str,
    ) -> BoxFuture<'a, gargouille_source::Result<Vec<gargouille_source::Person>>> {
        self.0
            .people_asked
            .lock()
            .unwrap()
            .push((item.clone(), text.to_owned()));
        let error = self.0.people_error.lock().unwrap().take();
        let found = self.0.people_found.lock().unwrap().clone();
        let gate = self.0.people_gate.lock().unwrap().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            error.map_or(Ok(found), Err)
        })
    }

    fn lookup<'a>(
        &'a self,
        query: &'a gargouille_source::Lookup,
    ) -> BoxFuture<'a, gargouille_source::Result<Vec<Item>>> {
        if let gargouille_source::Lookup::Search(text) = query {
            self.0.searched.lock().unwrap().push(text.clone());
            let error = self.0.lookup_error.lock().unwrap().take();
            let found = self.0.search_found.lock().unwrap().clone();
            return Box::pin(async move { error.map_or(Ok(found), Err) });
        }
        let gargouille_source::Lookup::Reference(key) = query else {
            return Box::pin(async { Err(SourceError::Unsupported) });
        };
        self.0.looked_up.lock().unwrap().push(key.clone());
        self.0.looked_up_by.lock().unwrap().push(self.3.clone());
        if let Some(error) = self.0.lookup_error.lock().unwrap().take() {
            return Box::pin(async move { Err(error) });
        }
        let found = self
            .0
            .found
            .lock()
            .unwrap()
            .iter()
            .filter(|item| item.key == *key)
            .cloned()
            .collect();
        Box::pin(async move { Ok(found) })
    }

    fn item<'a>(
        &'a self,
        key: &'a ItemKey,
        cached: Option<&'a gargouille_source::Validator>,
    ) -> BoxFuture<'a, gargouille_source::Result<Fetched<Item>>> {
        self.0
            .items_read
            .lock()
            .unwrap()
            .push((key.clone(), cached.map(|validator| validator.0.clone())));
        let next = self.0.items.lock().unwrap().pop_front();
        let gate = self.0.items_gate.lock().unwrap().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            next.unwrap_or(Ok(Fetched::Unchanged))
        })
    }

    fn details<'a>(
        &'a self,
        key: &'a ItemKey,
        cached: Option<&'a gargouille_source::Validator>,
    ) -> BoxFuture<'a, gargouille_source::Result<Fetched<Vec<Section>>>> {
        self.0
            .details_read
            .lock()
            .unwrap()
            .push((key.clone(), cached.map(|validator| validator.0.clone())));
        let next = self.0.details.lock().unwrap().pop_front();
        let gate = self.0.details_gate.lock().unwrap().take();
        let always = self.0.details_always.lock().unwrap().clone();
        let hangs = *self.0.details_hang.lock().unwrap();
        Box::pin(async move {
            if hangs {
                futures::future::pending::<()>().await;
            }
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            next.unwrap_or_else(|| {
                Ok(Fetched::Fresh {
                    value: always.unwrap_or_else(|| {
                        vec![Section::Facts(vec![gargouille_model::Fact {
                            label: "base".into(),
                            value: "main".into(),
                            branch: Some(gargouille_model::Branch::Base),
                        }])]
                    }),
                    validator: None,
                })
            })
        })
    }

    fn live(&self, _key: &ItemKey, sections: &[Section]) -> Option<gargouille_source::LiveSpec> {
        let running = sections.iter().any(|section| {
            matches!(section, Section::Checks(checks)
                if checks.iter().any(|check| check.status != gargouille_model::CheckStatus::Completed))
        });
        let every = (*self.0.live_every.lock().unwrap())?;
        running.then_some(gargouille_source::LiveSpec { every })
    }

    fn live_checks<'a>(
        &'a self,
        key: &'a ItemKey,
        _checks: &'a [gargouille_model::Check],
        cached: Option<&'a gargouille_source::Validator>,
    ) -> BoxFuture<'a, gargouille_source::Result<Fetched<Vec<gargouille_model::Check>>>> {
        self.0
            .live_read
            .lock()
            .unwrap()
            .push((key.clone(), cached.map(|validator| validator.0.clone())));
        let next = self.0.live_checks.lock().unwrap().pop_front();
        Box::pin(async move { next.unwrap_or(Ok(Fetched::Unchanged)) })
    }

    fn changes<'a>(
        &'a self,
        key: &'a ItemKey,
        range: &'a gargouille_model::ChangeRange,
    ) -> BoxFuture<'a, gargouille_source::Result<gargouille_model::Changes>> {
        self.0.changes_read.lock().unwrap().push((key.clone(), range.clone()));
        let changes = self.0.changes.lock().unwrap().clone();
        Box::pin(async move { changes.ok_or(SourceError::Unsupported) })
    }

    fn reads_in_background(&self, _item: &Item, care: Option<Care>) -> bool {
        assert_eq!(care, Some(Care::NeedsMe), "only what needs the user is asked about");
        *self.0.in_background.lock().unwrap()
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        action: &'a Action,
    ) -> BoxFuture<'a, gargouille_source::Result<Receipt>> {
        self.0
            .performed
            .lock()
            .unwrap()
            .push((target.key.clone(), action.clone()));
        self.0.threads.lock().unwrap().push(target.thread.clone());
        self.0.written_with.lock().unwrap().push(self.2.clone());
        let gate = self.0.perform_gate.lock().unwrap().take();
        let error = self.0.perform_error.lock().unwrap().take();
        let follow_ups = match action {
            Action::Comment { .. } => self.0.follow_up.lock().unwrap().take().into_iter().collect(),
            _ => Vec::new(),
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            if let Some(error) = error {
                return Err(error);
            }
            Ok(Receipt {
                follow_ups,
                ..Receipt::default()
            })
        })
    }
}

fn unchanged(state: FeedState) -> Poll {
    Poll {
        entries: Vec::new(),
        unchanged: true,
        complete: true,
        state,
        next_poll_after: None,
        quota: None,
    }
}

fn poll(entries: Vec<FeedEntry>, etag: &str) -> Poll {
    Poll {
        entries,
        unchanged: false,
        complete: true,
        state: FeedState {
            etag: Some(etag.into()),
            ..FeedState::default()
        },
        next_poll_after: None,
        quota: None,
    }
}

fn key(number: u64) -> ItemKey {
    ItemKey::change("fake", "example.com", "acme/widget", number)
}

fn issue(number: u64) -> ItemKey {
    ItemKey::issue("fake", "example.com", "acme/widget", number)
}

fn entry(number: u64, reason: Reason, updated_at: Timestamp) -> FeedEntry {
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
            updated_at,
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

// ----- a token store and a temp folder -----

/// The value the keychain keeps for agent `fake`'s secret variable `FAKE_API_KEY`.
const AGENT_SECRET: &str = "agent-secret-value";

/// The keychain: `read-token` for connection `fake`, and its write token when there is one.
#[derive(Default)]
struct FakeTokens(Option<&'static str>);

impl TokenStore for FakeTokens {
    fn get<'a>(&'a self, account: &'a str) -> BoxFuture<'a, crate::Result<Option<String>>> {
        let token = match account {
            "fake" => Some("read-token"),
            "fake:write" => self.0,
            // A secret variable of agent `fake`'s.
            "agent/fake/FAKE_API_KEY" => Some(AGENT_SECRET),
            _ => None,
        };
        Box::pin(async move { Ok(token.map(str::to_owned)) })
    }
}

pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "gargouille-engine-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            Timestamp::now().0
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SOURCES: &str = r#"
version = 1

[[connection]]
id = "fake"
kind = "fake"
url = "https://example.com"

[[feed]]
id = "inbox"
connection = "fake"
kind = "notifications"
"#;

/// An engine reading its feeds in the background.
fn start(dir: &TempDir, script: &Arc<Script>) -> Engine {
    let engine = start_idle(dir, script);
    engine.sync_in_background();
    engine
}

/// An engine that reads its feeds only when asked.
fn start_idle(dir: &TempDir, script: &Arc<Script>) -> Engine {
    start_with_agents(dir, script, AgentsConfig::default())
}

/// An engine with `agents`, reading its feeds only when asked.
fn start_with_agents(dir: &TempDir, script: &Arc<Script>, agents: AgentsConfig) -> Engine {
    Engine::start(EngineOptions {
        agents,
        ..scripted_options(dir, script)
    })
    .unwrap()
}

/// An engine on `sources`, reading its feeds only when asked.
fn start_with_sources(dir: &TempDir, script: &Arc<Script>, sources: &str) -> Engine {
    Engine::start(EngineOptions {
        sources: SourcesConfig::parse(sources).unwrap(),
        ..scripted_options(dir, script)
    })
    .unwrap()
}

/// An engine on [`SOURCES`] whose keychain holds `tokens`, reading its feeds only when asked.
fn start_with_tokens(dir: &TempDir, script: &Arc<Script>, tokens: FakeTokens) -> Engine {
    Engine::start(EngineOptions {
        tokens: Arc::new(tokens),
        ..scripted_options(dir, script)
    })
    .unwrap()
}

/// The options of an engine on [`SOURCES`], its source scripted by `script`.
fn scripted_options(dir: &TempDir, script: &Arc<Script>) -> EngineOptions {
    EngineOptions {
        sources: SourcesConfig::parse(SOURCES).unwrap(),
        kinds: vec![Arc::new(FakeKind(Arc::clone(script)))],
        pictures: Arc::new(Pictures(Arc::clone(&script.pictures))),
        ..options(dir)
    }
}

/// The options every test's engine starts from: everything it keeps in `dir`, no source, no
/// agent of the user's, nothing polled on its own, its sessions on this machine. A test changes
/// the fields it is about.
fn options(dir: &TempDir) -> EngineOptions {
    EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::default(),
        agents: AgentsConfig::default(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(gargouille_llm::HttpConnect),
        kinds: Vec::new(),
        tokens: Arc::new(FakeTokens::default()),
        poll_interval: Duration::from_secs(3600),
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        pictures: Arc::new(Offline),
        images: dir.0.join("images"),
        host: host(),
    }
}

/// This machine, its programs found on the tests' own `PATH`.
fn host() -> Arc<dyn gargouille_sandbox::SandboxProvider> {
    host_finding(gargouille_platform::ProgramPath::from_env())
}

/// This machine, its programs found on `path`.
fn host_finding(path: gargouille_platform::ProgramPath) -> Arc<dyn gargouille_sandbox::SandboxProvider> {
    let programs = gargouille_platform::Programs::fixed(path);
    Arc::new(gargouille_sandbox_host::HostProvider::new(programs))
}

/// Reads feed `id` once, now; returns once it is stored.
fn read_feed(engine: &Engine, id: &str) {
    let now = engine.shared.connections.now();
    let feed = Arc::clone(now.feeds().find(|feed| feed.config.id == id).unwrap());
    futures::executor::block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            crate::ready(&shared).await?;
            let connector = feed.connection.connector()?;
            crate::sync::poll_once(&shared, connector.as_ref(), &feed, &mut 0).await;
            Ok(())
        })
    }))
    .unwrap();
}

/// Waits until `engine`'s connections were tried, and that told: what comes next is the test's doing.
fn launched(engine: &Engine) {
    eventually(|| engine.status().borrow().ready);
}

/// What `engine` tells once [`launched`]: the first change is what the test does.
fn changes_from_now(engine: &Engine) -> tokio::sync::broadcast::Receiver<crate::Commit> {
    launched(engine);
    engine.changes()
}

/// Waits (up to 5 s) until `check` holds.
fn eventually(mut check: impl FnMut() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the condition never held");
}

fn inbox(engine: &Engine, query: InboxQuery) -> Vec<crate::InboxRow> {
    futures::executor::block_on(engine.inbox(query)).unwrap().rows
}

// ----- tests -----

#[test]
fn a_poll_reaches_the_inbox_and_its_changes_are_published() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::Subscribed, Timestamp(90)),
        ],
        "e1",
    )));
    let engine = start(&dir, &script);
    let mut changes = engine.changes();

    eventually(|| inbox(&engine, InboxQuery::default()).len() == 2);
    let needs_me = inbox(
        &engine,
        InboxQuery {
            care: Some(Care::NeedsMe),
            ..InboxQuery::default()
        },
    );
    assert_eq!(needs_me.len(), 1);
    assert_eq!(needs_me[0].item.key, key(1));
    assert_eq!(script.tokens_seen.lock().unwrap().as_deref(), Some("read-token"));
    // The poll was stored before we subscribed or after: either way the store is the truth, and
    // a later change is published.
    futures::executor::block_on(engine.set_care(key(2), Some(Care::Later))).unwrap();
    let commit =
        futures::executor::block_on(async {
            loop {
                let commit = changes.recv().await.unwrap();
                // Item 1's brief is told as its own change too.
                if commit.changes.iter().any(|change| {
                    change.entity == gargouille_store::Entity::ItemState && change.key == key(2).to_string()
                }) {
                    return commit;
                }
            }
        });
    assert_eq!(commit.changes.len(), 1);
}

#[test]
fn done_hides_an_item_here_and_marks_it_done_at_its_source() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Mention, Timestamp(100))], "e1")));
    let engine = start(&dir, &script);
    eventually(|| !inbox(&engine, InboxQuery::default()).is_empty());

    futures::executor::block_on(engine.mark_done(key(1), Origin::Click)).unwrap();
    assert!(
        inbox(&engine, InboxQuery::default()).is_empty(),
        "hidden at once, before the source answers"
    );
    // The source was told before the call resolved, with the thread its feed listed.
    assert!(script.performed.lock().unwrap().contains(&(key(1), Action::MarkDone)));
    assert_eq!(*script.threads.lock().unwrap(), [Some("thread-1".to_owned())]);

    let writes = engine.shared.store.read(|r| r.writes(10)).unwrap();
    eventually(|| {
        engine
            .shared
            .store
            .read(|r| r.writes(10))
            .unwrap()
            .first()
            .is_some_and(|w| w.status == "ok")
    });
    assert_eq!(
        (writes[0].action.as_str(), writes[0].origin.as_str()),
        ("mark_done", "click")
    );
}

#[test]
fn a_follow_up_is_performed_and_logged_with_its_parent() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Mention, Timestamp(100))], "e1")));
    *script.follow_up.lock().unwrap() = Some(Action::MarkDone);
    let engine = start(&dir, &script);
    eventually(|| !inbox(&engine, InboxQuery::default()).is_empty());

    futures::executor::block_on(engine.perform(key(1), Action::Comment { body: "LGTM".into() }, Origin::Click))
        .unwrap();

    let writes = engine.shared.store.read(|r| r.writes(10)).unwrap();
    assert_eq!(writes.len(), 2);
    let (follow_up, comment) = (&writes[0], &writes[1]);
    assert_eq!((comment.action.as_str(), comment.status.as_str()), ("comment", "ok"));
    assert_eq!(
        (follow_up.action.as_str(), follow_up.origin.as_str()),
        ("mark_done", "follow_up")
    );
    assert_eq!(follow_up.parent, Some(comment.id));
}

#[test]
fn an_item_closed_or_moved_is_read_again_so_its_state_is_the_sources() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Assigned, Timestamp(100))], "e1")));
    let engine = start(&dir, &script);
    eventually(|| !inbox(&engine, InboxQuery::default()).is_empty());
    let stored = |engine: &Engine| engine.shared.store.read(|r| r.item(&key(1))).unwrap().unwrap();

    // A source that finds nothing: the write still succeeds, the item stays as it was.
    futures::executor::block_on(engine.perform(key(1), Action::AssignToMe, Origin::Click)).unwrap();
    assert_eq!(stored(&engine).state, ItemState::Open);

    let mut closed = entry(1, Reason::Assigned, Timestamp(200)).item;
    closed.state = ItemState::Closed;
    *script.found.lock().unwrap() = vec![closed];
    futures::executor::block_on(engine.perform(key(1), Action::Close { with: None }, Origin::Click)).unwrap();
    assert_eq!(stored(&engine).state, ItemState::Closed, "read again after the write");
}

/// Waits until the feed was read more than `before` times, and the reader is idle again.
fn polled_after(engine: &Engine, before: u64) {
    let status = engine.status();
    eventually(|| {
        status
            .borrow()
            .feeds
            .get("inbox")
            .is_some_and(|feed| !feed.syncing && feed.polls > before)
    });
}

fn last_poll(engine: &Engine) -> u64 {
    engine.status().borrow().feeds.get("inbox").map_or(0, |feed| feed.polls)
}

/// A restart reads no feed before its next read is due (a change in the settings restarts the
/// engine: it must not read every feed again at once); asked, it reads at once.
#[test]
fn a_restart_waits_for_each_feeds_next_read_and_a_sync_asked_reads_at_once() {
    let dir = TempDir::new();
    let first = Arc::new(Script::default());
    let engine = start(&dir, &first);
    polled_after(&engine, 0);
    drop(engine);

    let second = Arc::new(Script::default());
    let engine = start(&dir, &second);
    std::thread::sleep(Duration::from_millis(300));
    let status = engine.status().borrow().feeds.get("inbox").cloned().unwrap_or_default();
    assert_eq!(status.polls, 0, "not read again: its next read is an hour away");
    assert!(
        status
            .next_poll_at
            .is_some_and(|at| at.0 > Timestamp::now().0 + 3_000_000),
        "it says when it is read next"
    );

    engine.sync_now();
    polled_after(&engine, 0);
}

#[test]
fn a_new_needs_me_item_is_notified_once() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let fresh = Timestamp(Timestamp::now().0 + 60_000);
    let engine = start(&dir, &script);
    // The first poll (nothing scripted: unchanged) is done before we listen.
    polled_after(&engine, 0);
    let mut notifications = engine.notifications();

    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, fresh),
            entry(2, Reason::Mention, Timestamp(1)),
        ],
        "e1",
    )));
    let before = last_poll(&engine);
    engine.sync_now();
    polled_after(&engine, before);
    let first = notifications.try_recv().unwrap();
    assert_eq!(first.key, key(1), "item 2 was known long before the engine started");
    assert!(notifications.try_recv().is_err());

    // The same version again: not told twice.
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, fresh)], "e2")));
    let before = last_poll(&engine);
    engine.sync_now();
    polled_after(&engine, before);
    assert!(script.polls.lock().unwrap().is_empty(), "the second poll ran");
    assert!(notifications.try_recv().is_err(), "the same version is not told twice");
}

/// Moved to Needs me by hand: the user knows of it, no notification on the next poll.
#[test]
fn an_item_moved_to_needs_me_by_hand_is_not_notified() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let fresh = Timestamp(Timestamp::now().0 + 60_000);
    let engine = start(&dir, &script);
    polled_after(&engine, 0);
    let mut notifications = engine.notifications();
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Author, fresh)], "e1")));
    let before = last_poll(&engine);
    engine.sync_now();
    polled_after(&engine, before);
    assert!(notifications.try_recv().is_err(), "Later: not told");

    futures::executor::block_on(engine.move_to(key(1), Care::NeedsMe)).unwrap();
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Author, fresh)], "e2")));
    let before = last_poll(&engine);
    engine.sync_now();
    polled_after(&engine, before);
    assert!(script.polls.lock().unwrap().is_empty(), "the second poll ran");
    assert!(notifications.try_recv().is_err(), "moved by hand: not told");
}

#[test]
fn a_sync_requested_while_a_feed_is_read_is_not_lost() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start(&dir, &script);
    polled_after(&engine, 0);
    // Ask twice in a row: the second request lands while the first poll may be running.
    let before = last_poll(&engine);
    engine.sync_now();
    engine.sync_now();
    polled_after(&engine, before);
    let between = last_poll(&engine);
    // Whatever the timing, one more poll follows a request made during a poll.
    engine.sync_now();
    polled_after(&engine, between);
}

#[test]
fn done_on_an_item_whose_source_is_not_connected_says_so() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Mention, Timestamp(100))], "e1")));
    let engine = start(&dir, &script);
    eventually(|| !inbox(&engine, InboxQuery::default()).is_empty());
    // Its token refused from now on.
    script.refused.lock().unwrap().push("fake".into());
    futures::executor::block_on(engine.token_changed("fake".into())).unwrap();

    let outcome = futures::executor::block_on(engine.mark_done(key(1), Origin::Click));

    assert!(matches!(outcome, Err(Error::NotConnected(_))), "{outcome:?}");
    assert!(inbox(&engine, InboxQuery::default()).is_empty(), "still done here");
}

#[test]
fn a_connections_source_is_its_kinds_and_none_for_one_not_configured() {
    let dir = TempDir::new();
    let engine = start_idle(&dir, &Arc::new(Script::default()));
    let id = engine.connections()[0].id.clone();
    let shown = engine.connection_identity(&id).map(|identity| identity.id);
    assert_eq!(shown, Some(engine.identities()[0].id));
    assert!(engine.connection_identity("nowhere").is_none());
    assert_eq!(
        engine
            .identity(&engine.connections()[0].kind)
            .map(|identity| identity.id),
        shown
    );
    assert!(engine.identity("a kind of a newer Gargouille").is_none());
}

#[test]
fn dropping_the_engine_inside_async_code_neither_blocks_nor_panics() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()));
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    runtime.block_on(async move { drop(engine) });
}

#[test]
fn a_failing_source_is_reported_in_the_status() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Unreachable("VPN down".into())));
    let engine = start(&dir, &script);
    let status = engine.status();
    eventually(|| {
        status
            .borrow()
            .connections
            .get("fake")
            .is_some_and(|c| c.offline_since.is_some())
    });
    let status = status.borrow();
    assert!(
        status.feeds["inbox"]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("VPN down"))
    );
}

const TWO_FEEDS: &str = r#"
version = 1

[[connection]]
id = "fake"
kind = "fake"
url = "https://example.com"

[[feed]]
id = "inbox"
connection = "fake"
kind = "notifications"

[[feed]]
id = "mentions"
connection = "fake"
kind = "notifications"
"#;

/// The next read of `feed` fails with `error`.
fn fail(script: &Script, feed: &str, error: SourceError) {
    script
        .by_feed
        .lock()
        .unwrap()
        .entry(feed.to_owned())
        .or_default()
        .push_back(Err(error));
}

/// What is wrong with connection `fake`, as the status says it, then as stored: its error and
/// whether it is offline.
fn connection(engine: &Engine) -> ((Option<String>, bool), (Option<String>, bool)) {
    let status = engine.status().borrow().connections["fake"].clone();
    let stored = engine
        .shared
        .store
        .read(|r| r.connection_status("fake"))
        .unwrap()
        .unwrap();
    (
        (status.error, status.offline_since.is_some()),
        (stored.last_error, stored.offline_since.is_some()),
    )
}

/// Two feeds through one connection (#57): one read fine does not hide that the other fails;
/// the connection is fine once both are.
#[test]
fn a_feeds_success_keeps_the_error_of_another_feed_of_its_connection() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    fail(&script, "inbox", SourceError::Other("boom".into()));
    fail(&script, "mentions", SourceError::Unreachable("VPN down".into()));
    let engine = start_with_sources(&dir, &script, TWO_FEEDS);

    read_feed(&engine, "inbox");
    read_feed(&engine, "mentions");
    let vpn = (Some("unreachable: VPN down".to_owned()), true);
    assert_eq!(connection(&engine), (vpn.clone(), vpn), "the last failure");

    // The offline feed reads fine: the connection is reached, the other feed still fails.
    read_feed(&engine, "mentions");
    let boom = (Some("boom".to_owned()), false);
    assert_eq!(
        connection(&engine),
        (boom.clone(), boom),
        "the other feed's error stays"
    );

    read_feed(&engine, "inbox");
    assert_eq!(
        connection(&engine),
        ((None, false), (None, false)),
        "nothing wrong any more"
    );
}

/// A connection is offline while one of its feeds cannot reach it, whatever another fails on;
/// the status and the store say the same (#57).
#[test]
fn a_connection_is_offline_while_one_of_its_feeds_cannot_reach_it() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    fail(&script, "mentions", SourceError::Unreachable("VPN down".into()));
    fail(&script, "inbox", SourceError::Unauthorized("bad token".into()));
    let engine = start_with_sources(&dir, &script, TWO_FEEDS);

    read_feed(&engine, "mentions");
    read_feed(&engine, "inbox");
    let refused = (Some("not authorized: bad token".to_owned()), true);
    assert_eq!(
        connection(&engine),
        (refused.clone(), refused),
        "mentions still cannot reach it"
    );
}

/// A feed that could not reach its connection, then fails on something else: it reaches it, so
/// the connection is not offline any more, in the status as in the store (#57).
#[test]
fn a_feed_failing_otherwise_after_being_offline_is_not_offline() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    fail(&script, "inbox", SourceError::Unreachable("VPN down".into()));
    fail(&script, "inbox", SourceError::Other("boom".into()));
    let engine = start_with_sources(&dir, &script, TWO_FEEDS);

    read_feed(&engine, "inbox");
    read_feed(&engine, "inbox");
    let boom = (Some("boom".to_owned()), false);
    assert_eq!(connection(&engine), (boom.clone(), boom));
}

/// A feed read fine while another of its connection fails at the same time: whichever order
/// they end in, the status and the store say the same (#57). The good read is held after it
/// looked at the other feeds and before it stores; the failure ends meanwhile, if it can.
#[test]
fn a_failure_meanwhile_is_not_wiped_by_a_read_fine() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    fail(&script, "mentions", SourceError::Other("boom".into()));
    let engine = start_with_sources(&dir, &script, TWO_FEEDS);
    futures::executor::block_on(engine.ready()).unwrap();
    let (there, reached) = futures::channel::oneshot::channel();
    let (go_on, held) = futures::channel::oneshot::channel();
    *engine.shared.hold_store_poll.lock().unwrap() = Some((there, held));

    let engine = Arc::new(engine);
    let inbox = std::thread::spawn({
        let engine = Arc::clone(&engine);
        move || read_feed(&engine, "inbox")
    });
    futures::executor::block_on(reached).unwrap();
    let mentions = std::thread::spawn({
        let engine = Arc::clone(&engine);
        move || read_feed(&engine, "mentions")
    });
    // The failure ends meanwhile when nothing holds it back.
    for _ in 0..50 {
        if mentions.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    go_on.send(()).unwrap();
    inbox.join().unwrap();
    mentions.join().unwrap();

    let boom = (Some("boom".to_owned()), false);
    assert_eq!(connection(&engine), (boom.clone(), boom));
}

/// A source reads again only what changed since what the store has (GitHub's subjects, #51):
/// after a restart, the stored versions reach the feed; a poll failing before it reported
/// anything stores nothing; a stand-in for an item not read again replaces nothing.
#[test]
fn a_feed_knows_what_is_stored_across_restarts_and_a_failed_poll_replaces_nothing() {
    let dir = TempDir::new();
    let first = Arc::new(Script::default());
    let mut merged = entry(1, Reason::Comment, Timestamp(100));
    merged.item.state = ItemState::Merged;
    merged.item.author_is_bot = true;
    first.polls.lock().unwrap().push_back(Ok(poll(vec![merged], "e1")));
    let engine = start_idle(&dir, &first);
    futures::executor::block_on(engine.sync_once()).unwrap();
    drop(engine);

    // A new process.
    let second = Arc::new(Script::default());
    let mut stand_in = entry(1, Reason::Comment, Timestamp(100));
    stand_in.item.state = ItemState::Unknown;
    stand_in.keep_stored_item = true;
    // Read since: what the feed says of the entry is still taken, only the item is kept.
    stand_in.unread = false;
    second.polls.lock().unwrap().extend([
        Err(SourceError::RateLimited { reset_at: None }),
        Ok(poll(vec![stand_in], "e2")),
    ]);
    let engine = start_idle(&dir, &second);
    futures::executor::block_on(engine.sync_once()).unwrap();
    let failed = engine.status().borrow().feeds["inbox"].error.clone();
    futures::executor::block_on(engine.sync_once()).unwrap();
    let recovered = engine.status().borrow().feeds["inbox"].error.clone();

    let states = second.states.lock().unwrap().clone();
    assert_eq!(states.len(), 2);
    for state in &states {
        assert_eq!(state.known.get(&key(1)), Some(&Timestamp(100)), "the stored version");
        assert_eq!(
            state.etag.as_deref(),
            Some("e1"),
            "the stored ETag, past the failed poll too"
        );
    }
    assert!(
        failed.is_some_and(|error| error.contains("rate")),
        "the failure is reported"
    );
    assert_eq!(recovered, None, "and cleared once a poll succeeds");
    let rows = inbox(&engine, InboxQuery::default());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].item.state, ItemState::Merged);
    assert!(rows[0].item.author_is_bot);
    assert!(
        !rows[0].unread,
        "the feed's own fields are still taken from the stand-in"
    );
}

/// Item `number` as its feed lists it, before its own read: its title, unknown state.
fn listed(number: u64) -> FeedEntry {
    let mut listed = entry(number, Reason::Mention, Timestamp(100));
    listed.item.title = format!("Listed {number}");
    listed.item.state = ItemState::Unknown;
    listed.item.author = None;
    listed.keep_stored_item = true;
    listed
}

/// The feed's progress, while it reads.
fn progress(engine: &Engine) -> Option<(u32, u32)> {
    engine
        .status()
        .borrow()
        .feeds
        .get("inbox")
        .and_then(|feed| feed.progress)
}

/// A first read of hundreds of subjects shows as it goes (#260): the listing is stored before the
/// subjects are read, the status says how far the read is, and the read items replace the
/// listed ones.
#[test]
fn a_feed_read_in_parts_shows_its_entries_before_it_ends() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (release, gate) = futures::channel::oneshot::channel();
    let read = vec![
        entry(1, Reason::Mention, Timestamp(100)),
        entry(2, Reason::Mention, Timestamp(100)),
    ];
    *script.staged.lock().unwrap() = Some(Staged {
        listed: vec![listed(1), listed(2)],
        gate,
        read: read.clone(),
        outcome: Ok(poll(read, "e1")),
    });
    let engine = start(&dir, &script);

    eventually(|| inbox(&engine, InboxQuery::default()).len() == 2);
    let rows = inbox(&engine, InboxQuery::default());
    assert!(rows.iter().all(|row| row.item.title.starts_with("Listed")), "as listed");
    assert_eq!(progress(&engine), Some((0, 2)));
    assert!(engine.status().borrow().feeds["inbox"].syncing);
    assert_eq!(engine.status().borrow().feeds["inbox"].name, "inbox");

    release.send(()).unwrap();
    polled_after(&engine, 0);
    assert_eq!(progress(&engine), None, "no progress once read");
    let rows = inbox(&engine, InboxQuery::default());
    assert!(rows.iter().all(|row| row.item.state == ItemState::Open), "as read");
}

/// A read stopped half-way (the quota spent) keeps what it stored, and says it failed.
#[test]
fn a_read_failing_after_its_listing_keeps_what_it_stored() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (release, gate) = futures::channel::oneshot::channel();
    *script.staged.lock().unwrap() = Some(Staged {
        listed: vec![listed(1), listed(2)],
        gate,
        read: vec![entry(1, Reason::Mention, Timestamp(100))],
        outcome: Err(SourceError::RateLimited { reset_at: None }),
    });
    let engine = start(&dir, &script);
    eventually(|| inbox(&engine, InboxQuery::default()).len() == 2);

    release.send(()).unwrap();
    polled_after(&engine, 0);

    let status = engine.status().borrow().feeds["inbox"].clone();
    assert!(status.error.is_some_and(|error| error.contains("rate")));
    assert_eq!(status.progress, None);
    let mut rows = inbox(&engine, InboxQuery::default());
    rows.sort_by_key(|row| row.item.title.clone());
    let titles: Vec<_> = rows.iter().map(|row| row.item.title.as_str()).collect();
    assert_eq!(titles, ["Change 1", "Listed 2"], "the read one, and the listed one");
    let cursor = engine.shared.store.read(|r| r.feed_cursor("inbox")).unwrap().unwrap();
    assert_eq!(cursor.etag, None, "read in full next time");
}

/// The network gone half-way: the read fails, the connection shows offline, what was reported
/// stays (#294).
#[test]
fn a_read_cut_off_half_way_says_offline_and_keeps_what_it_stored() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.reported.lock().unwrap() = Some((
        vec![(vec![listed(1), listed(2)], true)],
        Err(SourceError::Unreachable("VPN down".into())),
    ));
    let engine = start_idle(&dir, &script);

    futures::executor::block_on(engine.sync_once()).unwrap();

    let status = engine.status().borrow().clone();
    assert!(status.connections["fake"].offline_since.is_some(), "offline");
    assert!(
        status.feeds["inbox"]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("VPN down"))
    );
    assert_eq!(inbox(&engine, InboxQuery::default()).len(), 2, "the listing stays");
}

/// An empty part that is not the whole feed stores nothing (#294): no write, and a poll then
/// failing does not count as having stored something (it would tell about stored items again).
#[test]
fn an_empty_part_stores_nothing() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.ready()).unwrap();
    // A "needs me" item, fresh, stored without being told about.
    let fresh = entry(1, Reason::ReviewRequested, Timestamp(Timestamp::now().0 + 60_000));
    engine
        .shared
        .store
        .write(|w| w.put_feed("inbox", "fake", &[fresh], true))
        .unwrap();
    let mut notifications = engine.notifications();
    *script.reported.lock().unwrap() = Some((
        vec![(Vec::new(), false)],
        Err(SourceError::Unreachable("VPN down".into())),
    ));

    futures::executor::block_on(engine.sync_once()).unwrap();

    assert!(
        notifications.try_recv().is_err(),
        "nothing was stored by the poll: nothing to tell"
    );
}

#[test]
fn writing_to_an_unknown_item_is_an_error() {
    let dir = TempDir::new();
    let engine = start(&dir, &Arc::new(Script::default()));
    let outcome = futures::executor::block_on(engine.perform(key(9), Action::MarkRead, Origin::Click));
    assert!(matches!(outcome, Err(Error::UnknownItem(_))));
}

#[test]
fn feeds_are_read_only_once_asked() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Mention, Timestamp(100))], "e1")));
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.ready()).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        inbox(&engine, InboxQuery::default()).is_empty(),
        "nothing read in the background"
    );

    futures::executor::block_on(engine.sync_once()).unwrap();

    assert_eq!(inbox(&engine, InboxQuery::default()).len(), 1);
    assert!(engine.status().borrow().feeds["inbox"].last_poll_at.is_some());
}

#[test]
fn the_account_of_a_connection_is_asked_to_its_source() {
    let dir = TempDir::new();
    let engine = start_idle(&dir, &Arc::new(Script::default()));
    let check = futures::executor::block_on(engine.account("fake".into())).unwrap();
    assert_eq!(check.read.login, "me");
    assert_eq!(check.read.can_write(), Some(false), "the read token's own scopes");
    assert_eq!(check.write, None, "no write token: the read token is the one acting");
    assert!(matches!(
        futures::executor::block_on(engine.account("nope".into())),
        Err(Error::NotConnected(_))
    ));
}

#[test]
fn a_stored_write_token_is_checked_too() {
    let dir = TempDir::new();
    let engine = start_with_tokens(&dir, &Arc::new(Script::default()), FakeTokens(Some("write-token")));
    let check = futures::executor::block_on(engine.account("fake".into())).unwrap();
    assert_eq!(check.read.scopes, Scopes::Listed(vec!["read-token".into()]));
    assert_eq!(check.read.can_write(), Some(false));
    let write = check
        .write
        .clone()
        .expect("a write token is stored")
        .expect("it signs in");
    assert_eq!(
        write.scopes,
        Scopes::Listed(vec!["write-token".into()]),
        "asked with it"
    );
    assert_eq!(write.can_write(), Some(true));
    assert_eq!(
        check.can_write(),
        Some(true),
        "the connection acts with the write token"
    );
}

#[test]
fn a_check_says_which_of_the_connections_feeds_its_token_cannot_read() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let limit = |feed: &str| FeedLimit {
        feed: feed.into(),
        why: format!("no {feed} with this token"),
    };
    *script.cannot_read.lock().unwrap() = vec![limit("notifications"), limit("board")];
    let engine = start_idle(&dir, &script);
    let check = futures::executor::block_on(engine.account("fake".into())).unwrap();
    assert_eq!(
        check.unreadable,
        ["no notifications with this token"],
        "only the feeds it has: no board is read"
    );
}

/// Marks item 1 done on an engine whose keychain holds `write` as the write token; the token the
/// source was told with.
fn written_with(write: Option<&'static str>) -> Vec<Option<String>> {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Mention, Timestamp(100))], "e1")));
    let engine = start_with_tokens(&dir, &script, FakeTokens(write));
    engine.sync_in_background();
    eventually(|| !inbox(&engine, InboxQuery::default()).is_empty());
    futures::executor::block_on(engine.mark_done(key(1), Origin::Click)).unwrap();
    script.written_with.lock().unwrap().clone()
}

#[test]
fn writes_use_the_write_token_when_one_is_stored_and_the_read_token_otherwise() {
    assert_eq!(written_with(Some("write-token")), [Some("write-token".to_owned())]);
    assert_eq!(written_with(None), [Some("read-token".to_owned())]);
}

#[test]
fn a_connection_not_saved_is_tested_with_the_token_given_and_left_out() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let engine = start_idle(&dir, &script);
    // Its own connections connected first: they tell the fake their token too.
    futures::executor::block_on(engine.account("fake".into())).unwrap();
    let connection: ConnectionConfig =
        toml::from_str("id = \"new\"\nkind = \"fake\"\nurl = \"https://example.org\"\n").unwrap();
    let account =
        futures::executor::block_on(engine.test_connection(connection.clone(), Some("t0ken".into()))).unwrap();
    assert_eq!(account.login, "me");
    assert_eq!(account.scopes, Scopes::Listed(vec!["t0ken".into()]));
    assert_eq!(
        script.tokens_seen.lock().unwrap().as_deref(),
        Some("t0ken"),
        "connected with it"
    );
    assert!(
        matches!(
            futures::executor::block_on(engine.account("new".into())),
            Err(Error::NotConnected(_))
        ),
        "nothing is kept of it"
    );
    let unknown = ConnectionConfig {
        kind: "nope".into(),
        ..connection
    };
    assert!(matches!(
        futures::executor::block_on(engine.test_connection(unknown, None)),
        Err(Error::Config(_))
    ));
}

#[test]
fn done_on_an_item_no_feed_lists_with_a_thread_tells_the_source_nothing() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let mut unthreaded = entry(1, Reason::Mention, Timestamp(100));
    unthreaded.thread = None;
    script.polls.lock().unwrap().push_back(Ok(poll(vec![unthreaded], "e1")));
    let engine = start(&dir, &script);
    eventually(|| !inbox(&engine, InboxQuery::default()).is_empty());

    futures::executor::block_on(engine.mark_done(key(1), Origin::Click)).unwrap();

    assert!(script.performed.lock().unwrap().is_empty());
    assert!(
        engine.shared.store.read(|r| r.writes(10)).unwrap().is_empty(),
        "nothing to log"
    );
}

/// A move by hand takes the item out of done, in one change, and sticks across sync rounds until
/// its source changes the item again: then the rules decide again.
#[test]
fn an_item_moved_by_hand_stays_there_until_its_source_changes_it() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.polls.lock().unwrap().extend([
        Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")),
        Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e2")),
        Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(200))], "e3")),
    ]);
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();
    let row = |engine: &Engine| {
        let rows = inbox(
            engine,
            InboxQuery {
                include_done: true,
                ..InboxQuery::default()
            },
        );
        (rows[0].care, rows[0].done)
    };
    assert_eq!(row(&engine), (Care::NeedsMe, false));
    futures::executor::block_on(engine.mark_done(key(1), Origin::Click)).unwrap();
    assert_eq!(row(&engine), (Care::NeedsMe, true));

    let mut changes = engine.changes();
    futures::executor::block_on(engine.move_to(key(1), Care::Later)).unwrap();
    assert_eq!(row(&engine), (Care::Later, false), "out of done, in Later");
    let commit = futures::executor::block_on(async {
        loop {
            let commit = changes.recv().await.unwrap();
            if commit
                .changes
                .iter()
                .any(|change| change.entity == gargouille_store::Entity::ItemState)
            {
                return commit;
            }
        }
    });
    assert_eq!(commit.changes.len(), 1, "one change: the move shows everywhere at once");

    futures::executor::block_on(engine.sync_once()).unwrap();
    assert_eq!(
        row(&engine),
        (Care::Later, false),
        "a sync round finding the same version keeps it"
    );
    futures::executor::block_on(engine.sync_once()).unwrap();
    assert_eq!(
        row(&engine),
        (Care::NeedsMe, false),
        "changed at its source: the rules decide again"
    );
}

/// An item no feed lists is read by its key once, stored and published, and stays out of the
/// inbox; one not found is not asked again at once; one of no connection is not asked at all.
#[test]
fn an_item_never_synced_is_fetched_by_its_key_once() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    script
        .found
        .lock()
        .unwrap()
        .push(entry(9, Reason::Other, Timestamp(90)).item);
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();
    let mut changes = changes_from_now(&engine);

    let fetched = futures::executor::block_on(engine.fetch_item(key(9))).unwrap();
    assert_eq!(fetched.map(|item| item.title), Some("Change 9".to_owned()));
    let commit = futures::executor::block_on(changes.recv()).unwrap();
    assert!(
        commit
            .changes
            .iter()
            .any(|change| change.entity == gargouille_store::Entity::Item && change.key == key(9).to_string()),
        "published"
    );
    let stored = futures::executor::block_on(engine.stored_items(vec![key(9), key(1), key(8)])).unwrap();
    assert_eq!(
        stored.iter().map(|item| item.key.clone()).collect::<Vec<_>>(),
        [key(9), key(1)],
        "what is stored, feeds' or fetched"
    );
    let inbox = inbox(
        &engine,
        InboxQuery {
            include_done: true,
            ..InboxQuery::default()
        },
    );
    assert_eq!(inbox.len(), 1, "not in the inbox: no feed lists it");
    // Opened, it shows as any item: in no feed, with its details once read.
    let view = futures::executor::block_on(engine.item(key(9)))
        .unwrap()
        .expect("a fetched item opens");
    assert_eq!(
        (view.row.item.title.as_str(), view.row.feeds.len(), view.row.done),
        ("Change 9", 0, false)
    );
    futures::executor::block_on(engine.refresh_details(key(9))).unwrap();
    let view = futures::executor::block_on(engine.item(key(9))).unwrap().unwrap();
    assert!(view.sections.is_some(), "its details are read and shown");

    // Stored: read from the store, not the source.
    let again = futures::executor::block_on(engine.fetch_item(key(9))).unwrap();
    assert_eq!(again.map(|item| item.key), Some(key(9)));
    // Not found: asked once.
    assert_eq!(futures::executor::block_on(engine.fetch_item(key(8))).unwrap(), None);
    assert_eq!(futures::executor::block_on(engine.fetch_item(key(8))).unwrap(), None);
    // Of a host no connection reads: never asked.
    let elsewhere = ItemKey::change("fake", "elsewhere.example", "acme/widget", 9);
    assert_eq!(futures::executor::block_on(engine.fetch_item(elsewhere)).unwrap(), None);
    assert_eq!(*script.looked_up.lock().unwrap(), [key(9), key(8)]);
}

/// Two connections reading the same host, the first listed first.
const TWO_ON_ONE_HOST: &str = r#"
version = 1

[[connection]]
id = "first"
kind = "fake"
url = "https://example.com"
auth = "none"

[[connection]]
id = "second"
kind = "fake"
url = "https://example.com"
auth = "none"
"#;

fn fetch(engine: &Engine, number: u64) -> Option<Item> {
    futures::executor::block_on(engine.fetch_item(key(number))).unwrap()
}

/// A connection that did not connect is passed by for another on the same host; with none, the
/// key is not cached as missing: it is read once one connects.
#[test]
fn an_item_is_read_through_a_connected_connection_and_none_is_no_miss() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script.refused.lock().unwrap().push("first".into());
    script
        .found
        .lock()
        .unwrap()
        .push(entry(9, Reason::Other, Timestamp(90)).item);
    let engine = start_with_sources(&dir, &script, TWO_ON_ONE_HOST);
    assert!(fetch(&engine, 9).is_some(), "read through the second");
    assert_eq!(*script.looked_up_by.lock().unwrap(), ["second"]);
    drop(engine);

    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .refused
        .lock()
        .unwrap()
        .extend(["first".to_owned(), "second".to_owned()]);
    let engine = start_with_sources(&dir, &script, TWO_ON_ONE_HOST);
    assert!(fetch(&engine, 9).is_none());
    assert!(script.looked_up.lock().unwrap().is_empty(), "nothing to read through");
    assert!(!engine.shared.fetches.missed(&key(9)), "not connected is not missing");
}

/// A lookup rate limited or cut off is no miss: its connection is passed by meanwhile (for
/// another on the same host), and the key is read again once it may be.
#[test]
fn a_lookup_rate_limited_or_unreachable_passes_its_connection_by_and_is_no_miss() {
    for error in [
        SourceError::RateLimited {
            reset_at: Some(Timestamp(Timestamp::now().0 + 3_600_000)),
        },
        SourceError::Unreachable("no network".into()),
    ] {
        let dir = TempDir::new();
        let script = Arc::new(Script::default());
        script
            .found
            .lock()
            .unwrap()
            .push(entry(9, Reason::Other, Timestamp(90)).item);
        *script.lookup_error.lock().unwrap() = Some(error);
        let engine = start_with_sources(&dir, &script, TWO_ON_ONE_HOST);
        assert!(fetch(&engine, 9).is_none(), "the first failed");
        assert!(!engine.shared.fetches.missed(&key(9)));
        assert!(fetch(&engine, 9).is_some(), "read through the second meanwhile");
        assert_eq!(*script.looked_up_by.lock().unwrap(), ["first", "second"]);
    }
}

#[test]
fn an_item_view_has_its_row_details_and_actions() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();

    let view = futures::executor::block_on(engine.item(key(1))).unwrap().unwrap();
    assert_eq!((view.row.care, view.sections.is_none()), (Care::NeedsMe, true));
    assert_eq!(view.actions, [Action::MarkDone]);

    let mut changes = changes_from_now(&engine);
    futures::executor::block_on(engine.refresh_details(key(1))).unwrap();
    let commit = futures::executor::block_on(changes.recv()).unwrap();
    assert_eq!(commit.changes[0].entity, gargouille_store::Entity::Details);
    let view = futures::executor::block_on(engine.item(key(1))).unwrap().unwrap();
    assert!(matches!(
        view.sections.as_deref(),
        Some([gargouille_model::Section::Facts(_)])
    ));
    assert!(futures::executor::block_on(engine.item(key(9))).unwrap().is_none());
}

/// The pictures of an opened item's people are read in the background, kept on disk, and its
/// view gives their files (#521); a change says when they are there.
#[test]
fn an_opened_items_people_pictures_are_kept_and_given_to_its_view() {
    use gargouille_model::{Comment, Review, ReviewState, Section};
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let mut first = entry(1, Reason::ReviewRequested, Timestamp(100));
    first.item.author_avatar = Some("https://avatars.example.com/u/1".into());
    script.polls.lock().unwrap().push_back(Ok(poll(vec![first], "e1")));
    *script.details_always.lock().unwrap() = Some(vec![
        Section::Reviews(gargouille_model::Reviews {
            reviewers: vec![Review {
                reviewer: "ada".into(),
                state: ReviewState::Approved,
                body: None,
                at: None,
                mine: false,
                outdated: false,
                avatar: Some("https://avatars.example.com/u/2".into()),
            }],
            rules: Vec::new(),
        }),
        Section::Discussion(gargouille_model::Discussion {
            comments: vec![Comment {
                id: "1".into(),
                author: "grace".into(),
                author_is_bot: false,
                body: "Looks good.".into(),
                at: Timestamp(100),
                avatar: Some("https://avatars.example.com/u/1".into()),
                review: None,
                on_code: false,
            }],
            total: Some(1),
        }),
    ]);
    let png = |tag: &str| gargouille_source::http::Response {
        status: 200,
        headers: Vec::new(),
        body: [b"\x89PNG\r\n\x1a\n".as_slice(), tag.as_bytes()].concat(),
    };
    script
        .pictures
        .on(gargouille_source::http::Method::Get, "/u/1", png("1"))
        .on(gargouille_source::http::Method::Get, "/u/2", png("2"));
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();
    let view = futures::executor::block_on(engine.item(key(1))).unwrap().unwrap();
    assert!(view.avatars.is_empty(), "nothing read before it is opened or listed");
    let rows = futures::executor::block_on(engine.inbox(InboxQuery::default()))
        .unwrap()
        .rows;
    assert_eq!(rows[0].author_picture, None, "its row: initials until it is kept");

    let mut changes = engine.changes();
    futures::executor::block_on(engine.refresh_details(key(1))).unwrap();
    // Each picture is told once kept (its row's may come first, from the list): the item's view
    // has both after the change that told the last.
    let avatars = loop {
        let commit = futures::executor::block_on(changes.recv()).unwrap();
        if commit
            .changes
            .iter()
            .any(|change| change.entity == crate::Changed::Avatars && change.key == key(1).to_string())
        {
            let avatars = futures::executor::block_on(engine.item(key(1)))
                .unwrap()
                .unwrap()
                .avatars;
            if avatars.len() == 2 {
                break avatars;
            }
        }
    };

    assert_eq!(avatars.len(), 2, "each person's once");
    let author = &avatars["https://avatars.example.com/u/1"];
    assert!(author.starts_with(dir.0.join("avatars")));
    assert!(std::fs::read(author).unwrap().ends_with(b"1"));
    assert_eq!(
        script.pictures.sent().len(),
        2,
        "each picture read once, by the list or the opened item"
    );

    // The lists' rows draw their author's picture once it is kept.
    let rows = futures::executor::block_on(engine.inbox(InboxQuery::default()))
        .unwrap()
        .rows;
    assert_eq!(rows[0].author_picture.as_ref(), Some(author), "the inbox's row");
    let rows = futures::executor::block_on(engine.view(crate::ViewId::ReviewRequests)).unwrap();
    assert_eq!(rows[0].row.author_picture.as_ref(), Some(author), "a view's row");
}

/// The rows a list returns have their authors' pictures read, each once, without any item
/// being opened (#600): the inbox's rows and a view's draw them, and a change says when.
#[test]
fn a_rows_author_picture_is_read_without_opening_its_item() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let mut entries = vec![
        entry(1, Reason::ReviewRequested, Timestamp(300)),
        entry(2, Reason::ReviewRequested, Timestamp(200)),
        entry(3, Reason::ReviewRequested, Timestamp(100)),
    ];
    entries[0].item.author_avatar = Some("https://avatars.example.com/u/1".into());
    entries[1].item.author_avatar = Some("https://avatars.example.com/u/1".into());
    entries[2].item.author_avatar = Some("https://avatars.example.com/u/2".into());
    script.polls.lock().unwrap().push_back(Ok(poll(entries, "e1")));
    let png = |tag: &str| gargouille_source::http::Response {
        status: 200,
        headers: Vec::new(),
        body: [b"\x89PNG\r\n\x1a\n".as_slice(), tag.as_bytes()].concat(),
    };
    script
        .pictures
        .on(gargouille_source::http::Method::Get, "/u/1", png("1"))
        .on(gargouille_source::http::Method::Get, "/u/2", png("2"));
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();
    assert!(
        script.pictures.sent().is_empty(),
        "a sync alone reads no picture: a list does"
    );
    let mut changes = engine.changes();

    let rows = inbox(&engine, InboxQuery::default());
    assert!(
        rows.iter().all(|row| row.author_picture.is_none()),
        "initials until kept"
    );

    let mut told = std::collections::HashSet::new();
    eventually(|| {
        while let Ok(commit) = changes.try_recv() {
            told.extend(
                commit
                    .changes
                    .iter()
                    .filter(|change| change.entity == crate::Changed::Avatars)
                    .map(|change| change.key.clone()),
            );
        }
        (1..=3).all(|number| told.contains(&key(number).to_string()))
    });
    assert_eq!(script.pictures.sent().len(), 2, "each author's picture read once");
    let rows = inbox(&engine, InboxQuery::default());
    for row in &rows {
        let picture = row
            .author_picture
            .as_ref()
            .expect("the inbox's row draws its author's picture");
        assert!(picture.starts_with(dir.0.join("avatars")));
    }
    let view = futures::executor::block_on(engine.view(crate::ViewId::ReviewRequests)).unwrap();
    assert!(
        view.iter().all(|row| row.row.author_picture.is_some()),
        "a view's rows too"
    );
    assert!(script.details_read.lock().unwrap().is_empty(), "no item opened");
    assert_eq!(script.pictures.sent().len(), 2, "a kept picture is not read twice");
}

/// The pictures a list asks for go with the connection's token to its own host only: another
/// host's are read without credentials (#600).
#[test]
fn a_lists_pictures_take_the_token_only_to_the_connections_own_host() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let mut entries = vec![
        entry(1, Reason::ReviewRequested, Timestamp(200)),
        entry(2, Reason::ReviewRequested, Timestamp(100)),
    ];
    entries[0].item.author_avatar = Some("https://example.com/uploads/avatar/1.png".into());
    entries[1].item.author_avatar = Some("https://avatars.example.net/u/2".into());
    script.polls.lock().unwrap().push_back(Ok(poll(entries, "e1")));
    let png = gargouille_source::http::Response {
        status: 200,
        headers: Vec::new(),
        body: b"\x89PNG\r\n\x1a\n1".to_vec(),
    };
    script.own_pictures.0.on(
        gargouille_source::http::Method::Get,
        "/uploads/avatar/1.png",
        png.clone(),
    );
    script.pictures.on(gargouille_source::http::Method::Get, "/u/2", png);
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();

    let _ = inbox(&engine, InboxQuery::default());
    eventually(|| {
        inbox(&engine, InboxQuery::default())
            .iter()
            .all(|row| row.author_picture.is_some())
    });

    let own = script.own_pictures.0.sent();
    assert_eq!(own.len(), 1);
    assert_eq!(
        own[0].path, "https://example.com/uploads/avatar/1.png",
        "its own host's"
    );
    assert!(
        own[0]
            .headers
            .iter()
            .any(|(name, value)| name == "authorization" && value == TOKEN_MARKER),
        "with the connection's token"
    );
    let elsewhere = script.pictures.sent();
    assert_eq!(elsewhere.len(), 1);
    assert_eq!(elsewhere[0].path, "https://avatars.example.net/u/2", "another host's");
    assert!(
        elsewhere[0].headers.iter().all(|(name, _)| name != "authorization"),
        "without credentials"
    );
}

/// An opened item whose details cannot be read again (offline) still gets the pictures of the
/// people stored (#529).
#[test]
fn an_opened_items_stored_people_pictures_are_read_when_its_details_cannot_be() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let mut first = entry(1, Reason::ReviewRequested, Timestamp(100));
    first.item.author_avatar = Some("https://avatars.example.com/u/1".into());
    script.polls.lock().unwrap().push_back(Ok(poll(vec![first], "e1")));
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Unreachable("offline".into())));
    script.pictures.on(
        gargouille_source::http::Method::Get,
        "/u/1",
        gargouille_source::http::Response {
            status: 200,
            headers: Vec::new(),
            body: b"\x89PNG\r\n\x1a\n1".to_vec(),
        },
    );
    let engine = start_idle(&dir, &script);
    futures::executor::block_on(engine.sync_once()).unwrap();

    assert!(futures::executor::block_on(engine.refresh_details(key(1))).is_err());

    eventually(|| {
        !futures::executor::block_on(engine.item(key(1)))
            .unwrap()
            .unwrap()
            .avatars
            .is_empty()
    });
    let view = futures::executor::block_on(engine.item(key(1))).unwrap().unwrap();
    assert_eq!(view.avatars.len(), 1, "the author's, as stored");
}

#[test]
fn a_frontend_that_listens_before_syncing_misses_nothing() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let fresh = Timestamp(Timestamp::now().0 + 60_000);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, fresh)], "e1")));
    let engine = start_idle(&dir, &script);
    let mut notifications = engine.notifications();

    engine.sync_in_background();
    engine.sync_in_background();

    let told = futures::executor::block_on(notifications.recv()).unwrap();
    assert_eq!(told.key, key(1));
    polled_after(&engine, 0);
    assert_eq!(last_poll(&engine), 1, "one loop per feed, however often it is asked");
}

// ----- agent sessions -----

/// The fake agent `gargouille-agent` builds, next to this test binary's target directory: a
/// workspace test run (`cargo test --workspace`, `cargo nextest run --workspace`) builds it.
fn fake_agent() -> PathBuf {
    let name = format!("fake-agent{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no {name} above {}: run the tests of the whole workspace",
                exe.display()
            )
        })
}

/// An engine whose `agents.toml` (in `dir`) has the fake agent as `fake`, the default, with
/// `args`; and `missing`, whose program is nowhere.
fn start_with_fake_agent(dir: &TempDir, args: &[&str]) -> Engine {
    start_with_fake_agent_for(dir, args, &Arc::new(Script::default()), None)
}

/// An engine with the fake agent started with `args` (and `system_prompt` in `agents.toml`), its
/// source scripted by `script`.
fn start_with_fake_agent_for(
    dir: &TempDir,
    args: &[&str],
    script: &Arc<Script>,
    system_prompt: Option<&str>,
) -> Engine {
    let path = dir.0.join("agents.toml");
    let mut file = crate::AgentsFile::open(&path).unwrap();
    file.set_agent(&crate::NewAgent {
        id: "fake".into(),
        name: "Fake".into(),
        command: fake_agent().display().to_string(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: Vec::new(),
    })
    .unwrap();
    file.set_agent(&crate::NewAgent {
        id: "missing".into(),
        name: "Missing".into(),
        command: "gargouille-no-such-agent".into(),
        args: Vec::new(),
        env: Vec::new(),
    })
    .unwrap();
    file.set_default(Some("fake")).unwrap();
    file.save().unwrap();
    if let Some(system_prompt) = system_prompt {
        let text = std::fs::read_to_string(&path).unwrap().replacen(
            "id = \"fake\"\n",
            &format!("id = \"fake\"\nsystem_prompt = {}\n", toml::Value::from(system_prompt)),
            1,
        );
        std::fs::write(&path, text).unwrap();
    }
    let engine = start_with_agents(dir, script, AgentsConfig::load(&path).unwrap());
    engine.sync_in_background();
    engine
}

fn start_session(engine: &Engine, dir: &TempDir) -> crate::Result<gargouille_model::agent::SessionKey> {
    futures::executor::block_on(engine.start_session(
        "fake".into(),
        dir.0.clone(),
        gargouille_model::agent::StartOptions::default(),
    ))
}

/// The agent's words, in order.
fn said(events: &[gargouille_model::agent::SessionEvent]) -> String {
    use gargouille_model::agent::{MessageChunk, MessageRole, Update};

    events
        .iter()
        .filter_map(|event| match &*event.update {
            Update::Message(MessageChunk {
                role: MessageRole::Agent,
                text,
                ..
            }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_session_streams_its_updates_and_ends_its_turn() {
    use gargouille_model::agent::{SessionState, StopReason, Update};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let mut events = engine.agent_events();

    let session = start_session(&engine, &dir).unwrap();
    let stop = futures::executor::block_on(engine.prompt_text(session, "hello".into())).unwrap();

    assert_eq!(stop, StopReason::EndTurn);
    // Published before the turn ended.
    let received: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(received.iter().all(|event| event.session.as_ref() == Some(&session)));
    assert_eq!(said(&received), "Hello, world");
    assert!(
        received
            .iter()
            .any(|event| matches!(&*event.update, Update::ToolCall(call) if call.id == "call-1"))
    );
    assert_eq!(*received.first().unwrap().update, Update::State(SessionState::Running));
    assert_eq!(
        *received.last().unwrap().update,
        Update::State(SessionState::Idle {
            stop_reason: StopReason::EndTurn,
            error: None,
        })
    );

    futures::executor::block_on(engine.close_session(session)).unwrap();
    assert!(matches!(
        futures::executor::block_on(engine.prompt_text(session, "hello".into())),
        Err(Error::NotRunning(_))
    ));
}

/// What the agent of session `session` answers `prompt`: its last message.
fn answer(engine: &Engine, session: gargouille_model::agent::SessionKey, prompt: &str) -> String {
    use gargouille_model::agent::{Entry, MessageRole};

    futures::executor::block_on(engine.prompt_text(session, prompt.into())).unwrap();
    futures::executor::block_on(engine.session(session))
        .unwrap()
        .unwrap()
        .entries
        .into_iter()
        .rev()
        .find_map(|entry| match entry.entry {
            Entry::Message {
                role: MessageRole::Agent,
                text,
                ..
            } => Some(text),
            _ => None,
        })
        .unwrap_or_default()
}

/// How many sessions of agent `id` run with old settings.
fn outdated(engine: &Engine, id: &str) -> usize {
    futures::executor::block_on(engine.agents())
        .unwrap()
        .into_iter()
        .find(|agent| agent.id == id)
        .unwrap()
        .outdated_sessions
}

#[test]
fn changed_agents_apply_to_the_next_session_and_a_running_one_keeps_the_old_settings() {
    use crate::{EnvValue, secret_account};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let mut changes = engine.changes();
    let first = start_session(&engine, &dir).unwrap();
    assert!(!answer(&engine, first, "env").contains("FAKE_MODE="));
    assert_eq!(outdated(&engine, "fake"), 0);

    let path = dir.0.join("agents.toml");
    let mut file = crate::AgentsFile::open(&path).unwrap();
    file.set_variable("fake", "FAKE_MODE", &EnvValue::Plain("new".into()))
        .unwrap();
    file.set_variable(
        "fake",
        "FAKE_API_KEY",
        &EnvValue::Keychain(secret_account("fake", "FAKE_API_KEY")),
    )
    .unwrap();
    file.save().unwrap();
    futures::executor::block_on(engine.set_agents(AgentsConfig::load(&path).unwrap())).unwrap();

    let told = std::iter::from_fn(|| changes.try_recv().ok()).any(|commit| {
        commit
            .changes
            .iter()
            .any(|change| change.entity == crate::Changed::Agents)
    });
    assert!(told, "the frontends are told the agents changed");
    assert_eq!(
        outdated(&engine, "fake"),
        1,
        "the running session keeps the old settings"
    );
    assert!(
        !answer(&engine, first, "env").contains("FAKE_MODE="),
        "not stopped, nor started again"
    );

    let second = start_session(&engine, &dir).unwrap();
    let environment = answer(&engine, second, "env");
    assert!(environment.contains("FAKE_MODE=new"), "the new variable");
    assert!(
        environment.contains(&format!("FAKE_API_KEY={AGENT_SECRET}")),
        "the secret is read from the keychain when the agent starts"
    );
    assert_eq!(outdated(&engine, "fake"), 1, "the new one is up to date");
    futures::executor::block_on(engine.close_session(first)).unwrap();
    assert_eq!(outdated(&engine, "fake"), 0);
    futures::executor::block_on(engine.close_session(second)).unwrap();
}

#[test]
fn an_agent_starts_with_the_path_it_was_found_on_unless_it_sets_its_own() {
    use crate::EnvValue;

    let dir = TempDir::new();
    let fake = fake_agent();
    let bin = fake.parent().unwrap().to_owned();
    // The login shell's `PATH`, as resolved: the agent's directory and another one.
    let resolved = std::env::join_paths([bin.clone(), dir.0.join("tools")]).unwrap();
    let path = dir.0.join("agents.toml");
    let mut file = crate::AgentsFile::open(&path).unwrap();
    for id in ["fake", "own"] {
        file.set_agent(&crate::NewAgent {
            id: id.into(),
            name: id.into(),
            // A name, found on the resolved `PATH` only.
            command: fake.file_name().unwrap().to_string_lossy().into_owned(),
            args: Vec::new(),
            env: Vec::new(),
        })
        .unwrap();
    }
    file.set_variable("own", "PATH", &EnvValue::Plain("/its/own".into()))
        .unwrap();
    file.save().unwrap();
    let engine = Engine::start(EngineOptions {
        agents: AgentsConfig::load(&path).unwrap(),
        host: host_finding(gargouille_platform::ProgramPath::new(resolved.clone(), None)),
        ..scripted_options(&dir, &Arc::new(Script::default()))
    })
    .unwrap();
    let start = |agent: &str| {
        futures::executor::block_on(engine.start_session(
            agent.into(),
            dir.0.clone(),
            gargouille_model::agent::StartOptions::default(),
        ))
        .unwrap()
    };
    // The `PATH` an environment dump says; on Windows a variable's name has no case, and the
    // process keeps the one it inherited (`Path`).
    let path_of = |environment: &str| {
        environment.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            let same = if cfg!(windows) {
                name.eq_ignore_ascii_case("PATH")
            } else {
                name == "PATH"
            };
            same.then(|| value.to_owned())
        })
    };
    let found = start("fake");
    let environment = answer(&engine, found, "env");
    assert_eq!(
        path_of(&environment).as_deref(),
        Some(resolved.to_string_lossy().as_ref()),
        "the login shell's PATH"
    );
    let own = start("own");
    assert_eq!(
        path_of(&answer(&engine, own, "env")).as_deref(),
        Some("/its/own"),
        "its own PATH wins"
    );
}

#[test]
fn a_secret_variable_missing_from_the_keychain_says_so() {
    use crate::EnvValue;

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let path = dir.0.join("agents.toml");
    let mut file = crate::AgentsFile::open(&path).unwrap();
    file.set_variable("fake", "GONE_KEY", &EnvValue::Keychain("agent/fake/GONE_KEY".into()))
        .unwrap();
    file.save().unwrap();
    futures::executor::block_on(engine.set_agents(AgentsConfig::load(&path).unwrap())).unwrap();

    let error = start_session(&engine, &dir).unwrap_err().to_string();
    assert!(error.contains("GONE_KEY") && error.contains("keychain"), "{error}");
}

#[test]
fn a_turn_is_cancelled_through_the_engine() {
    use gargouille_model::agent::StopReason;

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let session = start_session(&engine, &dir).unwrap();

    let turn = engine.prompt_text(session, "wait".into());
    futures::executor::block_on(engine.cancel_turn(session)).unwrap();

    assert_eq!(futures::executor::block_on(turn).unwrap(), StopReason::Cancelled);
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

/// The next request `events` tell, and every update until it.
fn asked(
    events: &mut tokio::sync::broadcast::Receiver<gargouille_model::agent::SessionEvent>,
    seen: &mut Vec<gargouille_model::agent::Update>,
) -> gargouille_model::agent::Update {
    use gargouille_model::agent::Update;

    loop {
        let update = std::sync::Arc::unwrap_or_clone(events.blocking_recv().unwrap().update);
        seen.push(update.clone());
        if matches!(update, Update::PermissionRequested(_) | Update::QuestionAsked(_)) {
            return update;
        }
    }
}

fn closed(updates: &[gargouille_model::agent::Update]) -> Vec<gargouille_model::agent::CloseReason> {
    updates
        .iter()
        .filter_map(|update| match update {
            gargouille_model::agent::Update::RequestClosed { why, .. } => Some(*why),
            _ => None,
        })
        .collect()
}

#[test]
fn a_permission_request_waits_for_the_users_answer_through_the_engine() {
    use gargouille_model::agent::{CloseReason, PermissionAnswer, RequestId, SessionState, StopReason, Update};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let mut events = engine.agent_events();
    let session = start_session(&engine, &dir).unwrap();

    let turn = engine.prompt_text(session, "permission".into());
    let mut seen = Vec::new();
    let Update::PermissionRequested(request) = asked(&mut events, &mut seen) else {
        panic!("not a permission request");
    };
    let refused =
        futures::executor::block_on(engine.answer_permission(request.id, PermissionAnswer::Selected("yolo".into())));
    assert!(
        matches!(&refused, Err(Error::InvalidAnswer(problems)) if problems.len() == 1),
        "{refused:?}"
    );
    assert!(matches!(
        futures::executor::block_on(engine.answer_permission(RequestId(u64::MAX), PermissionAnswer::Cancelled)),
        Err(Error::UnknownRequest(_))
    ));
    futures::executor::block_on(
        engine.answer_permission(request.id, PermissionAnswer::Selected("allow-always".into())),
    )
    .unwrap();

    assert_eq!(futures::executor::block_on(turn).unwrap(), StopReason::EndTurn);
    seen.extend(std::iter::from_fn(|| {
        events
            .try_recv()
            .ok()
            .map(|event| std::sync::Arc::unwrap_or_clone(event.update))
    }));
    let words: Vec<_> = seen
        .iter()
        .filter_map(|update| match update {
            Update::Message(chunk) => Some(chunk.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(words, ["selected allow-always"]);
    assert_eq!(closed(&seen), [CloseReason::Answered]);
    let states: Vec<_> = seen
        .iter()
        .filter_map(|update| match update {
            Update::State(state) => Some(state.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        [
            SessionState::Running,
            SessionState::RequiresAction,
            SessionState::Running,
            SessionState::Idle {
                stop_reason: StopReason::EndTurn,
                error: None,
            }
        ]
    );
    assert!(matches!(
        futures::executor::block_on(engine.answer_permission(request.id, PermissionAnswer::Cancelled)),
        Err(Error::UnknownRequest(_))
    ));
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

#[test]
fn a_question_is_answered_through_the_engine_once_it_fits() {
    use gargouille_model::agent::{QuestionAnswer, StopReason, Update, Value};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let mut events = engine.agent_events();
    let session = start_session(&engine, &dir).unwrap();

    let turn = engine.prompt_text(session, "question".into());
    let Update::QuestionAsked(question) = asked(&mut events, &mut Vec::new()) else {
        panic!("not a question");
    };
    let refused = futures::executor::block_on(engine.answer_question(
        question.id,
        QuestionAnswer::Accept(vec![("age".into(), Value::Integer(-1))]),
    ));
    let Err(Error::InvalidAnswer(problems)) = refused else {
        panic!("not refused: {refused:?}");
    };
    let fields: Vec<_> = problems.iter().map(|problem| problem.field.as_deref()).collect();
    assert_eq!(fields, [Some("age"), Some("name")]);
    futures::executor::block_on(engine.answer_question(
        question.id,
        QuestionAnswer::Accept(vec![("name".into(), Value::Text("Ada".into()))]),
    ))
    .unwrap();

    assert_eq!(futures::executor::block_on(turn).unwrap(), StopReason::EndTurn);
    let received: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(said(&received), r#"accepted {"name":"Ada"}"#);
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

#[test]
fn cancelling_or_stopping_through_the_engine_answers_what_waits_cancelled() {
    use gargouille_model::agent::{CloseReason, StopReason};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let mut events = engine.agent_events();
    let session = start_session(&engine, &dir).unwrap();

    let turn = engine.prompt_text(session, "permission-wait".into());
    let mut seen = Vec::new();
    asked(&mut events, &mut seen);
    asked(&mut events, &mut seen);
    futures::executor::block_on(engine.cancel_turn(session)).unwrap();
    assert_eq!(futures::executor::block_on(turn).unwrap(), StopReason::Cancelled);
    let received: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(said(&received), "permission cancelled, question cancelled");
    seen.extend(
        received
            .into_iter()
            .map(|event| std::sync::Arc::unwrap_or_clone(event.update)),
    );
    assert_eq!(closed(&seen), [CloseReason::TurnCancelled, CloseReason::TurnCancelled]);

    let turn = engine.prompt_text(session, "permission".into());
    let mut seen = Vec::new();
    asked(&mut events, &mut seen);
    futures::executor::block_on(engine.close_session(session)).unwrap();
    let _ = futures::executor::block_on(turn);
    seen.extend(std::iter::from_fn(|| {
        events
            .try_recv()
            .ok()
            .map(|event| std::sync::Arc::unwrap_or_clone(event.update))
    }));
    assert_eq!(closed(&seen), [CloseReason::Stopped]);
}

/// A question about the new session asked as `session/new` is answered, before the engine knows
/// the session: published all the same, and answered.
#[test]
fn a_question_about_a_new_session_asked_at_once_is_published_and_answered() {
    use gargouille_model::agent::{QuestionAnswer, Update, Value};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &["--ask-at-new-session"]);
    let mut events = engine.agent_events();

    let session = start_session(&engine, &dir).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(asked(&mut events, &mut Vec::new()));
        events
    });
    let Ok(Update::QuestionAsked(question)) = rx.recv_timeout(Duration::from_secs(5)) else {
        panic!("no question published");
    };
    let stored = futures::executor::block_on(engine.session(session)).unwrap().unwrap();
    assert_eq!(question.session.as_ref(), Some(&stored.summary.agent_session));
    futures::executor::block_on(engine.answer_question(
        question.id,
        QuestionAnswer::Accept(vec![("name".into(), Value::Text("Ada".into()))]),
    ))
    .unwrap();

    let mut events = engine.agent_events();
    let mut answer = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while answer == "not answered" || answer.is_empty() {
        assert!(std::time::Instant::now() < deadline, "the agent got no answer");
        futures::executor::block_on(engine.prompt_text(session, "early-answer".into())).unwrap();
        answer = said(&std::iter::from_fn(|| events.try_recv().ok()).collect::<Vec<_>>());
    }
    assert_eq!(answer, r#"accepted {"name":"Ada"}"#);
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

/// An agent asking a question before it answers `initialize` (ACP v1 allowed it; v2, which
/// Gargouille asks for, does not): it does not start, and nothing is left waiting.
#[test]
fn an_agent_asking_before_it_initialises_does_not_start_and_nothing_waits() {
    for flag in ["--ask-at-initialize", "--fail-initialize"] {
        let dir = TempDir::new();
        let engine = start_with_fake_agent(&dir, &[flag]);
        let mut events = engine.agent_events();

        let failed = start_session(&engine, &dir);

        assert!(matches!(failed, Err(Error::Agent(_))), "{flag}: {failed:?}");
        let seen: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(seen.is_empty(), "{flag}: {seen:?}");
    }
}

/// The app quitting without stopping its sessions leaves no agent running.
#[cfg(target_os = "linux")]
#[test]
fn dropping_the_engine_ends_its_agents_and_their_processes() {
    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let mut events = engine.agent_events();
    let session = start_session(&engine, &dir).unwrap();
    futures::executor::block_on(engine.prompt_text(session, "pid".into())).unwrap();
    let pid = said(&std::iter::from_fn(|| events.try_recv().ok()).collect::<Vec<_>>());
    futures::executor::block_on(engine.prompt_text(session, "spawn".into())).unwrap();
    let child = said(&std::iter::from_fn(|| events.try_recv().ok()).collect::<Vec<_>>());

    drop(engine);

    // A zombie ended too: only its parent's wait is missing.
    let ended = |pid: &str| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, rest)| matches!(rest.trim_start().chars().next(), Some('Z' | 'X')))
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !(ended(&pid) && ended(&child)) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        ended(&pid) && ended(&child),
        "the agent {pid} and its child {child} ended"
    );
}

#[test]
fn the_agents_are_gargouilles_and_the_users_and_say_whether_they_are_installed() {
    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);

    let agents = futures::executor::block_on(engine.agents()).unwrap();

    let ids: Vec<&str> = agents.iter().map(|agent| agent.id.as_str()).collect();
    assert_eq!(ids, ["opencode", "claude", "codex", "fake", "missing"]);
    let fake = &agents[3];
    assert!(fake.installed && fake.is_default && !fake.built_in);
    assert_eq!(fake.name, "Fake");
    let missing = &agents[4];
    assert!(!missing.installed && !missing.is_default);
    assert!(agents[..3].iter().all(|agent| agent.built_in && !agent.is_default));
}

#[test]
fn an_agent_not_installed_or_unknown_is_told() {
    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);

    let missing =
        futures::executor::block_on(engine.start_session("missing".into(), dir.0.clone(), StartOptions::default()));
    assert!(
        matches!(&missing, Err(Error::Agent(crate::AgentFailure::NotInstalled { command })) if command == "gargouille-no-such-agent"),
        "{missing:?}"
    );
    assert!(matches!(
        futures::executor::block_on(engine.check_agent("missing".into())),
        Err(Error::Agent(crate::AgentFailure::NotInstalled { .. }))
    ));
    assert!(matches!(
        futures::executor::block_on(engine.start_session("nobody".into(), dir.0.clone(), StartOptions::default())),
        Err(Error::UnknownAgent(id)) if id == "nobody"
    ));
}

#[test]
fn checking_an_agent_tells_what_it_said_about_itself() {
    let dir = TempDir::new();
    let sign_in = dir.0.join("signed-in");
    let engine = start_with_fake_agent(&dir, &["--sign-in", sign_in.to_str().unwrap(), "--logout"]);

    let report = futures::executor::block_on(engine.check_agent("fake".into()))
        .unwrap()
        .report;

    assert_eq!(report.info.unwrap().name, "fake-agent");
    assert_eq!(report.protocol_version, 1);
    assert!(report.sign_out);
    let methods: Vec<&str> = report.sign_in.iter().map(|method| method.id.as_str()).collect();
    assert_eq!(methods, ["fake-login", "fake-terminal"]);
    // Neither advertised.
    assert_eq!(report.sign_in_status, None);
    assert_eq!(report.providers, None);
}

#[test]
fn checking_an_agent_tells_its_sign_in_state_and_providers_when_it_advertises_them() {
    use gargouille_model::agent::{AgentProvider, ProviderForm, ProviderRoute, SignInState, SignInStatus};

    let dir = TempDir::new();
    let providers = r#"[{"providerId":"main","supported":["anthropic"],"required":true,"current":{"apiType":"anthropic","baseUrl":"https://api.anthropic.com"}}]"#;
    let engine = start_with_fake_agent(
        &dir,
        &[
            "--protocol",
            "2",
            "--auth-status",
            r#"{"state":"not_required"}"#,
            "--providers",
            providers,
        ],
    );

    let report = futures::executor::block_on(engine.check_agent("fake".into()))
        .unwrap()
        .report;

    assert_eq!(
        report.sign_in_status,
        Some(SignInStatus {
            state: SignInState::NotRequired,
            accounts: Vec::new(),
        })
    );
    assert_eq!(
        report.providers,
        Some(vec![AgentProvider {
            id: "main".into(),
            forms: vec![ProviderForm::Anthropic],
            required: true,
            current: Some(ProviderRoute {
                form: ProviderForm::Anthropic,
                base_url: "https://api.anthropic.com".into(),
            }),
        }])
    );
}

#[test]
fn signing_in_through_the_engine_makes_the_next_session_work() {
    use crate::AgentFailure;
    use gargouille_model::agent::StopReason;

    let dir = TempDir::new();
    let sign_in = dir.0.join("signed-in");
    let engine = start_with_fake_agent(&dir, &["--sign-in", sign_in.to_str().unwrap(), "--logout"]);

    let signed_out = start_session(&engine, &dir);
    let Err(Error::Agent(AgentFailure::SignInRequired { methods })) = signed_out else {
        panic!("not a sign-in required: {signed_out:?}");
    };
    assert_eq!(methods.len(), 2);

    // A method run in a terminal is the user's to run: never sent.
    let terminal = futures::executor::block_on(engine.sign_in("fake".into(), "fake-terminal".into()));
    assert!(
        matches!(terminal, Err(Error::Agent(AgentFailure::Unsupported { .. }))),
        "{terminal:?}"
    );
    assert!(!sign_in.exists());

    futures::executor::block_on(engine.sign_in("fake".into(), "fake-login".into())).unwrap();
    let session = start_session(&engine, &dir).unwrap();
    assert_eq!(
        futures::executor::block_on(engine.prompt_text(session, "hello".into())).unwrap(),
        StopReason::EndTurn
    );
    futures::executor::block_on(engine.close_session(session)).unwrap();

    futures::executor::block_on(engine.sign_out("fake".into())).unwrap();
    assert!(matches!(
        start_session(&engine, &dir),
        Err(Error::Agent(AgentFailure::SignInRequired { .. }))
    ));
}

#[test]
fn signing_out_of_an_agent_that_cannot_is_unsupported() {
    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);

    let result = futures::executor::block_on(engine.sign_out("fake".into()));

    assert!(
        matches!(&result, Err(Error::Agent(crate::AgentFailure::Unsupported { what })) if what == "signing out"),
        "{result:?}"
    );
}

#[test]
fn an_agent_crashing_mid_turn_is_told_with_the_end_of_its_stderr() {
    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let session = start_session(&engine, &dir).unwrap();

    let result = futures::executor::block_on(engine.prompt_text(session, "crash".into()));

    let Err(Error::Agent(crate::AgentFailure::Crashed { stderr, .. })) = result else {
        panic!("not a crash: {result:?}");
    };
    assert!(stderr.ends_with("fake-agent: stderr line 50"), "{stderr}");
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

// ----- session state -----

/// The config options `events` told about `session`, in order.
fn config_told(
    events: &mut tokio::sync::broadcast::Receiver<gargouille_model::agent::SessionEvent>,
    session: gargouille_model::agent::SessionKey,
) -> Vec<Vec<(String, gargouille_model::agent::ConfigValue)>> {
    use gargouille_model::agent::Update;

    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event.session == Some(session))
        .filter_map(|event| match std::sync::Arc::unwrap_or_clone(event.update) {
            Update::ConfigOptions(options) => Some(
                options
                    .iter()
                    .map(|option| (option.id.clone(), option.current()))
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// The fake's options with these values.
fn config(model: &str, effort: &str, fast: bool) -> Vec<(String, gargouille_model::agent::ConfigValue)> {
    use gargouille_model::agent::ConfigValue;

    vec![
        ("model".to_owned(), ConfigValue::Id(model.to_owned())),
        ("effort".to_owned(), ConfigValue::Id(effort.to_owned())),
        ("fast".to_owned(), ConfigValue::Boolean(fast)),
    ]
}

#[test]
fn the_config_options_set_are_set_again_on_the_agents_next_session() {
    use gargouille_model::agent::ConfigValue;

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &["--config-options"]);
    let first = start_session(&engine, &dir).unwrap();
    let set = |id: &str, value| futures::executor::block_on(engine.set_config_option(first, id.into(), value));
    set("model", ConfigValue::Id("smart".into())).unwrap();
    set("effort", ConfigValue::Id("high".into())).unwrap();
    set("fast", ConfigValue::Boolean(true)).unwrap();
    futures::executor::block_on(engine.close_session(first)).unwrap();

    let mut events = engine.agent_events();
    let second = start_session(&engine, &dir).unwrap();

    // Published before the session is returned: as the agent opened it, then each choice set, in
    // the agent's order. `high` is offered once the model is `smart` only.
    assert_eq!(
        config_told(&mut events, second),
        [
            config("fast", "low", false),
            config("smart", "low", false),
            config("smart", "high", false),
            config("smart", "high", true),
        ]
    );
    futures::executor::block_on(engine.close_session(second)).unwrap();
}

#[test]
fn a_choice_no_longer_offered_is_skipped_and_kept_and_an_equal_one_not_sent() {
    use gargouille_model::agent::ConfigValue;

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &["--config-options"]);
    engine
        .shared
        .store
        .write(|w| {
            w.set_agent_choice("fake", "model", &ConfigValue::Id("retired".into()), Timestamp(1))?;
            w.set_agent_choice("fake", "effort", &ConfigValue::Id("low".into()), Timestamp(1))?;
            w.set_agent_choice("fake", "fast", &ConfigValue::Boolean(true), Timestamp(1))?;
            // Another agent's.
            w.set_agent_choice("missing", "fast", &ConfigValue::Boolean(false), Timestamp(1))
        })
        .unwrap();
    let mut events = engine.agent_events();

    let session = start_session(&engine, &dir).unwrap();

    assert_eq!(
        config_told(&mut events, session),
        [config("fast", "low", false), config("fast", "low", true)]
    );
    assert!(
        engine
            .shared
            .store
            .read(|r| r.agent_choices("fake"))
            .unwrap()
            .contains(&("model".to_owned(), ConfigValue::Id("retired".into())))
    );
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

#[test]
fn an_agent_crashing_while_a_remembered_choice_is_set_fails_the_session() {
    use gargouille_model::agent::ConfigValue;

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &["--config-options", "--crash-on-set-config"]);
    engine
        .shared
        .store
        .write(|w| w.set_agent_choice("fake", "fast", &ConfigValue::Boolean(true), Timestamp(1)))
        .unwrap();

    let result = start_session(&engine, &dir);

    let Err(Error::Agent(crate::AgentFailure::Crashed { stderr, .. })) = result else {
        panic!("not a crash: {result:?}");
    };
    assert!(
        stderr.ends_with("fake-agent: crashing at session/set_config_option"),
        "{stderr}"
    );
    assert_eq!(engine.shared.sessions.count(), 0);
}

#[test]
fn a_config_value_not_offered_is_refused_and_not_remembered() {
    use gargouille_model::agent::{ConfigError, ConfigValue};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &["--config-options"]);
    let session = start_session(&engine, &dir).unwrap();

    let result =
        futures::executor::block_on(engine.set_config_option(session, "effort".into(), ConfigValue::Id("high".into())));

    assert!(
        matches!(&result, Err(Error::InvalidConfigValue(ConfigError::NotOffered { .. }))),
        "{result:?}"
    );
    assert_eq!(engine.shared.store.read(|r| r.agent_choices("fake")).unwrap(), []);
    assert!(matches!(
        futures::executor::block_on(engine.set_config_option(
            gargouille_model::agent::SessionKey(i64::MAX),
            "fast".into(),
            ConfigValue::Boolean(true)
        )),
        Err(Error::UnknownSession(_))
    ));
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

#[test]
fn what_an_agent_tells_about_its_session_is_published() {
    use gargouille_model::agent::Update;

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let session = start_session(&engine, &dir).unwrap();
    let mut events = engine.agent_events();

    for prompt in ["plans", "commands", "usage", "notice", "compaction", "info"] {
        futures::executor::block_on(engine.prompt_text(session, prompt.into())).unwrap();
    }

    let updates: Vec<Update> = std::iter::from_fn(|| events.try_recv().ok())
        .inspect(|event| assert_eq!(event.session.as_ref(), Some(&session)))
        .map(|event| std::sync::Arc::unwrap_or_clone(event.update))
        .collect();
    let has = |which: fn(&Update) -> bool| updates.iter().any(which);
    assert!(has(|update| matches!(update, Update::Plan { .. })));
    assert!(has(|update| matches!(update, Update::PlanRemoved { .. })));
    assert!(has(|update| matches!(update, Update::Commands(_))));
    assert!(has(|update| matches!(update, Update::Usage { .. })));
    // Advertised by the engine's agents: the fake sends them.
    assert!(has(|update| matches!(update, Update::Notice { .. })));
    assert!(has(|update| matches!(update, Update::Compaction { .. })));
    assert!(has(|update| matches!(update, Update::CompactionSummary { .. })));
    assert!(has(|update| matches!(update, Update::SessionInfo { .. })));
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

/// v2 patches: a field left out is unchanged, `null` clears it; stored so.
#[test]
fn patches_keep_what_they_leave_out_and_clear_what_they_null() {
    use gargouille_model::agent::{CompactionStatus, Entry, SummaryContent};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &["--protocol", "2"]);
    let session = start_session(&engine, &dir).unwrap();

    futures::executor::block_on(engine.prompt_text(session, "patches".into())).unwrap();

    let transcript = futures::executor::block_on(engine.session(session)).unwrap().unwrap();
    let usage = transcript.usage.unwrap();
    // The usage without a cost keeps the one told before.
    assert_eq!(usage.used, 20);
    assert_eq!(usage.cost.map(|cost| cost.amount), Some(0.5));
    let compaction = transcript
        .entries
        .iter()
        .find_map(|entry| match &entry.entry {
            Entry::Compaction { status, summary, .. } => Some((status.clone(), summary.clone())),
            _ => None,
        })
        .unwrap();
    // The summary alone: still completed.
    assert_eq!(
        compaction,
        (
            CompactionStatus::Completed,
            vec![SummaryContent::Text("kept, again".into())]
        )
    );

    futures::executor::block_on(engine.prompt_text(session, "patches-clear".into())).unwrap();

    let usage = futures::executor::block_on(engine.session(session))
        .unwrap()
        .unwrap()
        .usage
        .unwrap();
    assert_eq!((usage.used, usage.cost), (30, None));
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

#[test]
fn cancelling_a_turn_through_the_engine_publishes_its_unfinished_tool_calls_cancelled() {
    use gargouille_model::agent::{StopReason, ToolStatus, Update};

    let dir = TempDir::new();
    let engine = start_with_fake_agent(&dir, &[]);
    let session = start_session(&engine, &dir).unwrap();
    let mut events = engine.agent_events();

    let turn = engine.prompt_text(session, "tools-wait".into());
    loop {
        if let Update::ToolCall(call) = std::sync::Arc::unwrap_or_clone(events.blocking_recv().unwrap().update)
            && call.id == "tool-3"
        {
            break;
        }
    }
    futures::executor::block_on(engine.cancel_turn(session)).unwrap();

    assert_eq!(futures::executor::block_on(turn).unwrap(), StopReason::Cancelled);
    let statuses: Vec<(String, Option<ToolStatus>)> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match std::sync::Arc::unwrap_or_clone(event.update) {
            Update::ToolCall(call) => Some((call.id, call.status)),
            _ => None,
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("tool-1".to_owned(), Some(ToolStatus::Cancelled)),
            ("tool-2".to_owned(), Some(ToolStatus::Cancelled)),
            ("tool-1".to_owned(), Some(ToolStatus::Completed)),
        ]
    );
    futures::executor::block_on(engine.close_session(session)).unwrap();
}

#[cfg(unix)]
mod apart;
mod attachments;
mod background;
mod briefs;
mod connections;
mod context;
mod default_views;
mod details;
mod feeds;
mod git;
mod item_events;
mod items;
mod links;
mod live;
mod models;

mod palette;
mod prompt;
mod providers;
mod review;
mod round;
mod routed;
#[cfg(unix)]
mod sandboxed;
mod sessions;
mod shown;
mod sign_in;
mod stacks;
mod subagents;
mod views;

/// The inbox searched: free text and qualifiers over what is stored, done items included.
#[test]
fn the_inbox_is_searched_with_free_text_and_qualifiers() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let mut cache = entry(1, Reason::ReviewRequested, Timestamp(100));
    cache.item.title = "Add a cache in front of the reader".into();
    cache.item.author = Some("ada".into());
    cache.item.labels = vec![gargouille_model::Label {
        name: "performance".into(),
        color: None,
    }];
    let mut crash = entry(2, Reason::Assigned, Timestamp(90));
    crash.item.title = "Crash on start".into();
    crash.item.item_type = ItemType::Issue;
    crash.item.key = ItemKey::issue("fake", "example.com", "acme/infra", 2);
    let mut draft = entry(3, Reason::Author, Timestamp(80));
    draft.item.state = ItemState::Draft;
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![cache, crash, draft], "e1")));
    let engine = start(&dir, &script);
    eventually(|| inbox(&engine, InboxQuery::default()).len() == 3);
    futures::executor::block_on(engine.mark_done(key(3), Origin::Click)).unwrap();

    let found = |said: &str| -> Vec<String> {
        inbox(
            &engine,
            InboxQuery {
                include_done: true,
                care: None,
                search: crate::Search::parse(said),
            },
        )
        .into_iter()
        .map(|row| row.item.title)
        .collect()
    };
    assert_eq!(found("").len(), 3, "an empty search keeps everything");
    assert_eq!(found("CACHE reader"), ["Add a cache in front of the reader"]);
    assert_eq!(
        found("performance"),
        ["Add a cache in front of the reader"],
        "labels too"
    );
    assert_eq!(found("repo:infra"), ["Crash on start"]);
    assert_eq!(found("author:ada is:pr"), ["Add a cache in front of the reader"]);
    assert_eq!(found("reason:assigned"), ["Crash on start"]);
    assert_eq!(found("is:done"), ["Change 3"]);
    assert_eq!(found("is:draft"), ["Change 3"]);
    assert_eq!(
        found("from:inbox -is:done -is:issue"),
        ["Add a cache in front of the reader"]
    );
    assert_eq!(found("from:fake").len(), 3, "the connection, or its kind");
    assert_eq!(found("from:elsewhere"), Vec::<String>::new());
}
