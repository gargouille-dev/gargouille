//! What a source kind implements: GitHub, GitLab and Jira today, any forge or tracker tomorrow.
//!
//! A **kind** ([`SourceKind`]) is registered once and turns a configured **connection**
//! (`sources.toml`: github.com, an enterprise GitHub, a self-hosted GitLab…) into a
//! [`Connector`]. A connector reads **feeds** (notifications, a board, a query) and items, and
//! performs **actions**. Everything optional has a default that says it is unsupported, so a kind
//! implements only what it has and a gap stays visible.
//!
//! Reads use the connection's read token; only [`Connector::perform`] uses the write token.

mod config;
mod error;
pub mod http;
mod link;
mod references;
#[cfg(any(test, feature = "test-support"))]
pub mod replay;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
pub use gargouille_model::Quota;
use gargouille_model::{
    Action, Care, ChangeRange, Changes, FeedEntry, Item, ItemKey, ItemLink, Section, SourceIdentity, Timestamp,
};

pub use config::{Auth, ConnectionConfig, FeedConfig, Secrets, TokenUse};
pub use error::{Error, Result};
pub use link::{LinkTail, hex, linked_items, number_id, parse_link};
pub use references::{
    Found, ReferenceContext, SourceHost, find_references, links, plain_reference, reference, starts_reference,
};

/// A source kind: GitHub, GitLab, Jira. Registered once; connects each configured connection.
pub trait SourceKind: Send + Sync {
    /// Its id in `sources.toml` and in item keys: `github`, `gitlab`, `jira`.
    fn id(&self) -> &'static str;

    /// Someone the source names `login` in an item's discussion (its author, a reviewer), as a
    /// comment mentions them; `None` when a login there is not one a comment can mention (Jira
    /// names people by their display name).
    fn person(&self, _login: &str) -> Option<Person> {
        None
    }

    /// The feeds a connection of this kind can read.
    fn feed_kinds(&self) -> &'static [FeedKind];

    /// A connector for `connection`, with its tokens from `secrets`.
    ///
    /// # Errors
    ///
    /// When the configuration is invalid for this kind (a bad URL, a missing token).
    fn connect(&self, connection: &ConnectionConfig, secrets: &dyn Secrets) -> Result<Arc<dyn Connector>>;

    /// The settings a connection of this kind may have besides `id`, `kind`, `url` and `auth`:
    /// anything else is reported as unknown (a typo, or a newer version's).
    fn connection_options(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether `connection` can read a feed of kind `feed`: the settings offer only those. All of
    /// them by default; a feed that needs an account, or one kind of site, says so here.
    fn offers_feed(&self, _feed: &str, _connection: &ConnectionConfig) -> bool {
        true
    }

    /// The views a connection of this kind gives with no setup ([`DefaultView`]), in their order:
    /// each read through a list feed created with the connection.
    fn default_views(&self) -> &'static [DefaultView] {
        &[]
    }

    /// The settings a feed of kind `feed` may have besides `id`, `connection`, `kind` and `name`.
    fn feed_options(&self, _feed: &str) -> &'static [&'static str] {
        &[]
    }

    /// The item a link names, if it belongs to this kind, and what it points at there (a
    /// comment, the files…), read from the link alone. What this kind does not recognise after
    /// the item, or an id that cannot be one, is no target: the link is still its item's.
    fn parse_link(&self, _text: &str) -> Option<ItemLink> {
        None
    }

    /// Whether `link`, one of its own to a comment ([`LinkTarget::Comment`](gargouille_model::LinkTarget::Comment)),
    /// may be to a comment on the code: its links don't tell which it is, so it is looked for in
    /// the conversation, then in the review's threads. `false` when they do.
    fn may_be_on_code(&self, _link: &ItemLink) -> bool {
        false
    }

    /// The anchor its links give the file at `path` in a change
    /// ([`LinkTarget::File`](gargouille_model::LinkTarget::File)): what finds, among a change's
    /// files ([`ChangedFile::path`](gargouille_model::ChangedFile::path)), the one a link points
    /// at. `None` when its links name no file.
    fn file_anchor(&self, _path: &str) -> Option<String> {
        None
    }

    /// How `key`, one of its items, is written where it is shown and in a text an agent reads,
    /// without its source and host: the notation [`find_references`](Self::find_references)
    /// reads back. By default `owner/repo#12` for an issue and a pull request alike (GitHub,
    /// Gitea, Forgejo), and a ticket's own key; a kind writing otherwise (GitLab's
    /// `group/project!34` for a merge request) says so here.
    fn reference(&self, key: &ItemKey) -> String {
        plain_reference(key)
    }

    /// How its items are shown: its name, its mark, its colours.
    fn identity(&self) -> SourceIdentity;

    /// How Gargouille's own git reaches this kind's repositories on `connection` (a clone, a
    /// fetch, a push the user asked for), with the connection's token; `None` when it cannot.
    fn git_access(&self, _connection: &ConnectionConfig) -> Option<GitAccess> {
        None
    }

    /// Whether its connectors act at the source (mark done, open a pull request): the settings
    /// then offer a connection a token of its own to write with. False by default.
    fn writes(&self) -> bool {
        false
    }

    /// Whether a connection of this kind is worth adding without an account, for public data
    /// only (a public Jira): the settings offer it then. False by default: a forge is read with
    /// the user's account.
    fn reads_without_account(&self) -> bool {
        false
    }

    /// The forge's own command-line tool whose login can give a connection at `url` its token
    /// (`gh`, `glab`), if it has one. Gargouille only describes it here: the app looks for it on
    /// `PATH` and runs it once, when the user asks.
    fn login_cli(&self, _url: &str) -> Option<LoginCli> {
        None
    }

    /// The items of this kind `text` names: its links, and its bare references (`#12`, `!34`,
    /// `KEY-12`) read in `context`. Spans may overlap other kinds'; [`find_references`] merges
    /// them.
    fn find_references(&self, text: &str, _context: &ReferenceContext) -> Vec<Found> {
        linked_items(self, text)
    }
}

/// One configured connection of a kind.
pub trait Connector: Send + Sync {
    /// Who its read token belongs to and what that token may do (the settings' "Test" button,
    /// onboarding). A write token is checked through a connector given it alone.
    fn account(&self) -> BoxFuture<'_, Result<Account>>;

    /// Who the read token belongs to: [`Account::login`]. The engine asks once per connection, to
    /// know the user's own items; a kind that knows already (it asked for its own needs) says so
    /// without asking again.
    fn login(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { Ok(self.account().await?.login) })
    }

    /// The choices for a feed's settings: my projects, my filters…
    fn options(&self, _kind: &str) -> BoxFuture<'_, Result<Vec<FeedOption>>> {
        unsupported()
    }

    /// Reads a feed. `state` is what the previous poll returned: a source uses it for conditional
    /// requests (`ETag`) and incremental reads (cursor). A read taking many requests tells
    /// `report` how it goes: the entries read so far, stored before it ends (and kept when it then
    /// fails), and how far it is.
    fn poll<'a>(
        &'a self,
        feed: &'a FeedConfig,
        state: &'a FeedState,
        report: &'a dyn PollReport,
    ) -> BoxFuture<'a, Result<Poll>>;

    /// An item's details, as sections. With `cached`, the source may answer
    /// [`Fetched::Unchanged`] without reading them again. A running check is as
    /// [`live_checks`](Connector::live_checks) would give it, its state and its steps: a whole
    /// read replacing a live one never drops them (#907).
    fn details<'a>(
        &'a self,
        _key: &'a ItemKey,
        _cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<Section>>>> {
        unsupported()
    }

    /// Reads the picture at `url` this connection's source named (a person's avatar),
    /// conditionally on `etag`, with the connection's credentials: only when `url` is on the
    /// connection's own host ([`http::picture`]; a self-hosted instance's pictures may need
    /// them). `None` otherwise: the caller reads it without any credentials.
    fn picture<'a>(&'a self, _url: &'a str, _etag: Option<&'a str>) -> Option<BoxFuture<'a, Result<http::Response>>> {
        None
    }

    /// Reads the file at `url` when it is one of this connection's attachments (an image a user
    /// put in a description or a comment, on the source's own host), with the connection's
    /// credentials, its body `max_body` bytes at most. A redirect away from the host (a signed
    /// URL on a storage host) is answered as is ([`http::Request::redirect_back`]), for the
    /// caller to follow without credentials. `None` when `url` is no attachment of this
    /// connection's, or not on its own host: the caller reads it without any credentials.
    ///
    /// Each kind knows its attachments' URLs; the credentials never go to another host
    /// ([`http::on_host`]).
    fn attachment<'a>(&'a self, _url: &'a str, _max_body: usize) -> Option<BoxFuture<'a, Result<http::Response>>> {
        None
    }

    /// What to keep re-reading while a panel shows the item (running CI jobs), and how often.
    fn live(&self, _key: &ItemKey, _sections: &[Section]) -> Option<LiveSpec> {
        None
    }

    /// Reads again the running ones of `checks` (an item's, as last read): where each stands and
    /// its steps; the others as they were. With `cached` (what the previous live read returned),
    /// the source may answer [`Fetched::Unchanged`] without reading them again. The engine calls
    /// it every [`LiveSpec::every`] while [`live`](Connector::live) asks and the item is shown.
    fn live_checks<'a>(
        &'a self,
        _key: &'a ItemKey,
        _checks: &'a [gargouille_model::Check],
        _cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<gargouille_model::Check>>>> {
        unsupported()
    }

    /// Whether an item's details are read in the background, given how much it matters to the
    /// user: a "needs me" pull request's, for the rules (its reviews) and its brief. The engine
    /// asks only about the items that need the user and may still be open
    /// ([`ItemState::may_be_open`](gargouille_model::ItemState::may_be_open)), not known yet
    /// included, and reads one it says yes for each time its update time changes, and again
    /// every ten minutes only while its checks run (#797: an open page reads them live,
    /// [`Connector::live`]). `false` (the default): only when it is opened.
    fn reads_in_background(&self, _item: &Item, _care: Option<Care>) -> bool {
        false
    }

    /// The changes of pull or merge request `key` over `range`, for its review: its commits, the
    /// files the range changes with their patches (within [`gargouille_model::MAX_PATCHES`]; the
    /// files past what one review reads said in [`Changes::files_left_out`]), and its review
    /// threads. Read with the read token, never stored.
    fn changes<'a>(&'a self, _key: &'a ItemKey, _range: &'a ChangeRange) -> BoxFuture<'a, Result<Changes>> {
        unsupported()
    }

    /// Items found another way than through a feed: a reference, the change of a branch, a search.
    fn lookup<'a>(&'a self, _query: &'a Lookup) -> BoxFuture<'a, Result<Vec<Item>>> {
        unsupported()
    }

    /// Item `key` read again from its source, conditionally on `cached` (the validator its
    /// previous read gave) when the source can: [`Fetched::Unchanged`] then costs what a
    /// conditional request costs there. `Err(NotFound)` when it is not there, or not of this
    /// connection. The default reads it as [`Lookup::Reference`] does, always
    /// `Fresh { validator: None }`: for a source without conditional requests (Jira).
    fn item<'a>(&'a self, key: &'a ItemKey, _cached: Option<&'a Validator>) -> BoxFuture<'a, Result<Fetched<Item>>> {
        Box::pin(async move {
            let found = self.lookup(&Lookup::Reference(key.clone())).await?;
            let value = found.into_iter().next().ok_or(Error::NotFound)?;
            Ok(Fetched::Fresh { value, validator: None })
        })
    }

    /// People who can be mentioned in a comment on `item` (what follows an `@`) whose handle or
    /// name matches `text`: those of the item's repository, project or site first, then the
    /// source's other users; one page each, in the source's order, each person once. Asked as the
    /// user types (the engine paces it apart from searches); nothing is asked for a blank text.
    fn people<'a>(&'a self, _item: &'a ItemKey, _text: &'a str) -> BoxFuture<'a, Result<Vec<Person>>> {
        unsupported()
    }

    /// Repositories the user works on, for clone pickers.
    fn repositories(&self) -> BoxFuture<'_, Result<Vec<Repository>>> {
        unsupported()
    }

    /// The actions a click may perform on the item, with the ids they need taken from `sections`.
    fn actions(&self, _item: &Item, _sections: &[Section]) -> Vec<Action> {
        Vec::new()
    }

    /// Opens a pull or merge request in `repository` (`acme/widget`) with the write token: branch
    /// `change.head`, pushed already, into `change.base`. The new item.
    fn open_change<'a>(&'a self, _repository: &'a str, _change: &'a ChangeRequest) -> BoxFuture<'a, Result<Item>> {
        unsupported()
    }

    /// Performs `action` on `target` with the write token. It may take several requests;
    /// follow-ups (mark the notification done after a comment) are returned for the engine to
    /// perform and log.
    fn perform<'a>(&'a self, _target: &'a Target, _action: &'a Action) -> BoxFuture<'a, Result<Receipt>> {
        unsupported()
    }
}

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(async { Err(Error::Unsupported) })
}

/// A feed a kind can read: `notifications`, `project`, `jql`…; an event feed or a list feed
/// ([`FeedKind::event`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedKind {
    /// Its id in `sources.toml`.
    pub id: &'static str,
    /// What it is, for settings.
    pub label: &'static str,
    /// Whether it is a board: its entries carry their column (`board_status`), and its view
    /// shows them in columns.
    pub board: bool,
    /// Whether it is an event feed: what happened that concerns the user (a notification, a
    /// to-do item). Its items reach the inbox, the tray, notifications and briefs. A list feed
    /// (what matches a query now: a search, a board, an assigned list) feeds views only.
    pub event: bool,
    /// Why it may stop working, when it rests on what its source does not promise to keep (an
    /// undocumented API): the settings mark it experimental, with this.
    pub experimental: Option<&'static str>,
}

/// A view a connection gives with no setup ("My pull requests"): read through a list feed of
/// the kind's own, created with the connection, which the user may hide
/// ([`ConnectionConfig::hidden_views`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultView {
    /// Its id, among its kind's: what `hidden_views` names.
    pub id: &'static str,
    /// Its name, as the Views place shows it.
    pub name: &'static str,
    /// The kind of list feed it reads ([`FeedKind::id`]).
    pub feed: &'static str,
    /// That feed's settings, as `sources.toml` would give them.
    pub options: &'static [(&'static str, &'static str)],
}

impl DefaultView {
    /// The list feed it reads through `connection`: id `<connection>/<view>`, named as the view.
    #[must_use]
    pub fn feed_config(&self, connection: &str) -> FeedConfig {
        FeedConfig {
            id: format!("{connection}/{}", self.id),
            connection: connection.to_owned(),
            kind: self.feed.to_owned(),
            name: Some(self.name.to_owned()),
            options: self
                .options
                .iter()
                .map(|(option, value)| ((*option).to_owned(), serde_json::Value::String((*value).to_owned())))
                .collect(),
        }
    }
}

/// What a feed's previous poll left for the next one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedState {
    /// Where to continue from (a time, a page token).
    pub cursor: Option<String>,
    /// For a conditional request.
    pub etag: Option<String>,
    /// When the feed was last read.
    pub last_poll_at: Option<Timestamp>,
    /// The stored update time of each item the feed listed: a source need not read an item again
    /// when the feed says it has not changed since (see [`FeedEntry::keep_stored_item`]).
    pub known: HashMap<ItemKey, Timestamp>,
}

/// What a poll returned.
#[derive(Debug, Clone, PartialEq)]
pub struct Poll {
    /// The entries read; empty when `unchanged`.
    pub entries: Vec<FeedEntry>,
    /// Nothing changed since the previous poll (a 304): keep the entries already stored.
    pub unchanged: bool,
    /// Every page was read. When not, the engine keeps the previous `ETag`, so the next poll reads
    /// everything again.
    pub complete: bool,
    /// The state for the next poll.
    pub state: FeedState,
    /// The earliest the source wants to be polled again (its own poll interval).
    pub next_poll_after: Option<Duration>,
    /// What is left of the quota.
    pub quota: Option<Quota>,
}

/// Where a poll tells how it goes before it ends, so that a long read (a first one, of hundreds of
/// notifications) shows as it goes. A poll that fails after reporting entries leaves them stored.
pub trait PollReport: Send + Sync {
    /// Entries read so far, to store now; resolves once they are. With `complete`, they are every
    /// entry the feed lists (a listing read in full, its items maybe not yet): the others leave
    /// the feed. Without, they add to or update what is stored. The poll's result still carries
    /// every entry: these only show sooner.
    fn entries(&self, entries: Vec<FeedEntry>, complete: bool) -> BoxFuture<'_, ()>;

    /// How far the read is: `done` of `total` steps (subjects read, pages).
    fn progress(&self, done: u32, total: u32);
}

/// A [`PollReport`] that drops what it is told, for a caller that wants only a poll's result.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unreported;

impl PollReport for Unreported {
    fn entries(&self, _entries: Vec<FeedEntry>, _complete: bool) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn progress(&self, _done: u32, _total: u32) {}
}

/// What identifies a version of an item's details (an `ETag`, an update time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validator(pub String);

/// A read that may find nothing new.
#[derive(Debug, Clone, PartialEq)]
pub enum Fetched<T> {
    /// Same as the cached version.
    Unchanged,
    /// A new version, with what identifies it.
    Fresh {
        /// The value.
        value: T,
        /// What identifies it, for the next conditional read.
        validator: Option<Validator>,
    },
}

/// What to keep re-reading while an item is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveSpec {
    /// How often.
    pub every: Duration,
}

/// An item to find without a feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// A known item (a pasted link, a reference in a body).
    Reference(ItemKey),
    /// A search in the source's own syntax (GitHub's issue search, GitLab's, JQL): one page, in
    /// the order each kind says, asked only when the user chooses it; nothing is asked for a blank
    /// text.
    Search(String),
}

/// What a token says of what it may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scopes {
    /// Its scopes, as the source names them (a GitHub classic token, a GitLab token).
    Listed(Vec<String>),
    /// A fine-grained token: it has permissions, which the source does not list.
    FineGrained,
    /// The source says nothing of them: the token may do what its account may (Jira).
    NotListed,
}

/// Who one token belongs to, and what it may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The login.
    pub login: String,
    /// What the token says it may do.
    pub scopes: Scopes,
    /// The scopes it lacks to read what Gargouille reads, as the source names them; only from
    /// listed scopes.
    pub missing_to_read: Vec<String>,
    /// The scopes it lacks to act (mark done, open a pull request).
    pub missing_to_write: Vec<String>,
    /// The feeds it cannot read whatever it is given (a GitHub fine-grained token and the
    /// notifications), and why.
    pub cannot_read: Vec<FeedLimit>,
}

/// A kind of feed a token cannot read, and why, in the user's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedLimit {
    /// The kind of feed (`FeedKind::id`).
    pub feed: String,
    /// Why, and what to use instead.
    pub why: String,
}

impl Account {
    /// Whether it reads what Gargouille reads: none of the scopes it needs is missing.
    #[must_use]
    pub fn can_read(&self) -> bool {
        self.missing_to_read.is_empty()
    }

    /// Whether it can act: not when a scope it needs is known to be missing; `None` when the
    /// token does not say (its scopes are not listed).
    #[must_use]
    pub fn can_write(&self) -> Option<bool> {
        if !self.missing_to_write.is_empty() {
            return Some(false);
        }
        match self.scopes {
            Scopes::Listed(_) => Some(true),
            Scopes::FineGrained | Scopes::NotListed => None,
        }
    }
}

/// A choice for a feed's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedOption {
    /// What goes in `sources.toml`.
    pub value: String,
    /// What the user sees.
    pub label: String,
}

/// Someone a comment can mention, as a source's people search finds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Who they are at the source (`ada`): a GitHub or GitLab username, a Jira account's id on
    /// Cloud or name on Server.
    pub handle: String,
    /// The handle as people read it (`ada`); none when the source has only an id nobody reads
    /// (a Jira Cloud account): then they are shown by their name.
    pub shown: Option<String>,
    /// What a comment writes to mention them, as the source reads it once posted: `@ada` on
    /// GitHub and GitLab, `[~accountid:…]` on Jira Cloud, `[~name]` on Jira Server.
    pub mention: String,
    /// Their name, when the source gives one apart from the handle.
    pub name: Option<String>,
    /// Their picture's URL.
    pub avatar: Option<String>,
}

/// A repository the user works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// `acme/widget`, `group/sub/app`.
    pub path: String,
    /// The URL to clone.
    pub clone_url: String,
    /// Its default branch.
    pub default_branch: Option<String>,
}

/// How Gargouille's own git reaches a kind's repositories over HTTPS, with a connection's token
/// as the password of HTTP Basic authentication. The token goes to git in its environment only,
/// for that one process, scoped to [`GitAccess::base_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitAccess {
    /// Where its repositories are, ending with `/`: `https://github.com/`. A repository's URL is
    /// this, its path and `.git`.
    pub base_url: String,
    /// The user name going with a token: `x-access-token` on GitHub, `oauth2` on GitLab.
    pub username: &'static str,
    /// Where a pull or merge request's head is, before its number and `/head`: `refs/pull`
    /// (`refs/pull/12/head`), `refs/merge-requests`.
    pub change_refs: &'static str,
}

impl GitAccess {
    /// The URL git clones, fetches and pushes `repository` (`acme/widget`) at.
    #[must_use]
    pub fn clone_url(&self, repository: &str) -> String {
        format!("{}{}.git", self.base_url, repository.trim_matches('/'))
    }

    /// The ref of pull or merge request `number`'s head: `refs/pull/12/head`.
    #[must_use]
    pub fn change_ref(&self, number: u64) -> String {
        format!("{}/{number}/head", self.change_refs)
    }
}

/// A forge's command-line tool that prints the token of its login for a host:
/// [`SourceKind::login_cli`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCli {
    /// The program, looked up on `PATH`: `gh`.
    pub program: &'static str,
    /// What makes it print the token for the connection's host on its standard output, and
    /// nothing (or fail) when it has no login there: `auth token --hostname github.com`.
    pub token_args: Vec<String>,
}

/// A pull or merge request to open: [`Connector::open_change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequest {
    /// The branch it brings, pushed to the repository already.
    pub head: String,
    /// The branch it goes into.
    pub base: String,
    /// Its title.
    pub title: String,
    /// Its description.
    pub body: String,
}

/// What an action applies to: the item, and the thread a feed listed it in (a GitHub
/// notification, a GitLab todo), which is what marking it done acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The item.
    pub key: ItemKey,
    /// The source's id for the feed entry, when a feed of this connection listed one.
    pub thread: Option<String>,
}

/// What performing an action returned.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Receipt {
    /// What the write created (a comment, a review), when the source says.
    pub link: Option<String>,
    /// Actions to perform next, each logged on its own.
    pub follow_ups: Vec<Action>,
    /// What is left of the quota.
    pub quota: Option<Quota>,
}

/// Whether `id` (a run's, a job's, a pipeline's), taken from what a source said, may go into an
/// endpoint's path: digits only, at least one.
#[must_use]
pub fn is_number(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())
}

/// Whether `path` (`acme/widget`, `group/sub/project`), taken from untrusted text, may go into
/// an endpoint's path: `segments` segments, each of letters, digits, `-`, `_` and `.`, none empty
/// nor `.` or `..` (no escape either: `%` is no such character).
#[must_use]
pub fn is_safe_path(path: &str, segments: std::ops::RangeInclusive<usize>) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    segments.contains(&parts.len())
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_safe_path_has_its_segments_and_no_dot_segment_or_escape() {
        assert!(is_safe_path("acme/widget", 2..=2));
        assert!(is_safe_path("acme/tools/cli", 2..=20));
        assert!(is_safe_path("acme/widget.js", 2..=2), "a dot inside a name is fine");
        for path in [
            "acme/..",
            "../widget",
            "acme/.",
            "acme//widget",
            "acme/%2e%2e",
            "acme/wid get",
            "acme",
            "a/b/c",
            "",
        ] {
            assert!(!is_safe_path(path, 2..=2), "{path:?}");
        }
        assert!(!is_safe_path("acme/../cli", 2..=20));
    }

    struct Minimal;

    impl Connector for Minimal {
        fn account(&self) -> BoxFuture<'_, Result<Account>> {
            Box::pin(async {
                Ok(Account {
                    login: "me".into(),
                    cannot_read: Vec::new(),
                    scopes: Scopes::NotListed,
                    missing_to_read: Vec::new(),
                    missing_to_write: Vec::new(),
                })
            })
        }

        fn poll<'a>(
            &'a self,
            _feed: &'a FeedConfig,
            state: &'a FeedState,
            _report: &'a dyn PollReport,
        ) -> BoxFuture<'a, Result<Poll>> {
            Box::pin(async move {
                Ok(Poll {
                    entries: Vec::new(),
                    unchanged: true,
                    complete: true,
                    state: state.clone(),
                    next_poll_after: None,
                    quota: None,
                })
            })
        }
    }

    #[test]
    fn a_connector_implementing_only_reads_reports_the_rest_unsupported() {
        let connector = Minimal;
        let key = ItemKey::issue("github", "github.com", "acme/widget", 1);
        futures::executor::block_on(async {
            assert!(matches!(connector.details(&key, None).await, Err(Error::Unsupported)));
            assert!(matches!(
                connector
                    .perform(
                        &Target {
                            key: key.clone(),
                            thread: None
                        },
                        &Action::MarkDone
                    )
                    .await,
                Err(Error::Unsupported)
            ));
            assert!(matches!(connector.repositories().await, Err(Error::Unsupported)));
            assert!(matches!(
                connector.changes(&key, &ChangeRange::All).await,
                Err(Error::Unsupported)
            ));
            let change = ChangeRequest {
                head: "fix".into(),
                base: "main".into(),
                title: "Fix".into(),
                body: String::new(),
            };
            assert!(matches!(
                connector.open_change("acme/widget", &change).await,
                Err(Error::Unsupported)
            ));
            let search = Lookup::Search("crash".into());
            assert!(matches!(connector.lookup(&search).await, Err(Error::Unsupported)));
        });
        assert!(connector.live(&key, &[]).is_none());
    }

    #[test]
    fn a_repository_and_a_changes_head_are_found_from_the_git_access() {
        let access = GitAccess {
            base_url: "https://github.com/".into(),
            username: "x-access-token",
            change_refs: "refs/pull",
        };
        assert_eq!(access.clone_url("acme/widget"), "https://github.com/acme/widget.git");
        assert_eq!(access.change_ref(12), "refs/pull/12/head");
    }
}
