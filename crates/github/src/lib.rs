//! GitHub and GitHub Enterprise as a source kind: the notifications feed, a project's board and an
//! issue search as feeds, pull request and issue details as sections, and the writes a click makes:
//! a notification done, a comment, a merge, a failed run rerun, a branch updated, ready for review.
//!
//! Everything goes through the REST API with the shared HTTP client of `gargouille-source`, so
//! conditional requests, rate limits and errors behave like every other kind.

mod api;
mod details;
mod links;
mod me;
mod notifications;
mod people;
mod projects;
#[cfg(test)]
mod tests;

mod references;
mod review;
mod search;
mod stacks;
mod writes;

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use gargouille_model::{
    Action, Care, CheckStatus, Item, ItemKey, ItemLink, ItemRef, ItemState, ItemType, Label, Section, Timestamp,
};
use gargouille_source::http::{Authorization, Http, Method, Request, Response, Transport};
use gargouille_source::{
    Account, Auth, ChangeRequest, ConnectionConfig, Connector, DefaultView, Error, FeedConfig, FeedKind, FeedLimit,
    FeedState, Fetched, GitAccess, LiveSpec, LoginCli, Lookup, Poll, PollReport, Receipt, Result, Scopes, Secrets,
    SourceKind, Target, TokenUse, Validator,
};

/// The kind's id, in `sources.toml` and in item keys.
pub const KIND: &str = "github";

/// How many pages of repositories (100 each) the clone picker lists at most.
const REPOSITORY_PAGES: usize = 10;

/// How often running checks are re-read while a panel shows them.
const LIVE_EVERY: Duration = Duration::from_secs(10);
/// How often a stack shown whose checks run is read again: whole, two requests, so less often.
const STACK_LIVE_EVERY: Duration = Duration::from_secs(30);

/// GitHub's reactions, its eight, in its order, by the names its API gives them.
pub const REACTIONS: &[gargouille_model::Reaction] = &[
    gargouille_model::Reaction::new("+1", "👍", "Thumbs up"),
    gargouille_model::Reaction::new("-1", "👎", "Thumbs down"),
    gargouille_model::Reaction::new("laugh", "😄", "Laugh"),
    gargouille_model::Reaction::new("hooray", "🎉", "Hooray"),
    gargouille_model::Reaction::new("confused", "😕", "Confused"),
    gargouille_model::Reaction::new("heart", "❤", "Heart"),
    gargouille_model::Reaction::new("rocket", "🚀", "Rocket"),
    gargouille_model::Reaction::new("eyes", "👀", "Eyes"),
];

/// How GitHub's items are shown: its mark ([Simple Icons](https://simpleicons.org) 15.22.0, CC0,
/// `assets/mark.svg`) and its colours.
pub const IDENTITY: gargouille_model::SourceIdentity = gargouille_model::SourceIdentity {
    id: "github",
    name: "GitHub",
    mark: include_bytes!("../assets/mark.svg"),
    color_light: 0x18_17_17,
    color_dark: 0xF0_F6_FC,
    reactions: REACTIONS,
};

/// The GitHub source kind.
#[derive(Debug, Clone, Copy, Default)]
pub struct GitHub;

impl SourceKind for GitHub {
    fn id(&self) -> &'static str {
        KIND
    }

    fn person(&self, login: &str) -> Option<gargouille_source::Person> {
        // A login is one word: anything else is no one to mention.
        if login.is_empty() || login.contains(char::is_whitespace) {
            return None;
        }
        Some(gargouille_source::Person {
            handle: login.to_owned(),
            shown: Some(login.to_owned()),
            mention: format!("@{login}"),
            name: None,
            avatar: None,
        })
    }

    fn identity(&self) -> gargouille_model::SourceIdentity {
        IDENTITY
    }

    fn find_references(
        &self,
        text: &str,
        context: &gargouille_source::ReferenceContext,
    ) -> Vec<gargouille_source::Found> {
        references::find(self, text, context)
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        &[
            FeedKind {
                id: notifications::FEED,
                label: "Notifications",
                board: false,
                event: true,
                experimental: None,
            },
            FeedKind {
                id: projects::FEED,
                label: "A project's board",
                board: true,
                event: false,
                experimental: None,
            },
            FeedKind {
                id: search::FEED,
                label: "An issue search",
                board: false,
                event: false,
                experimental: None,
            },
        ]
    }

    fn connect(&self, connection: &ConnectionConfig, secrets: &dyn Secrets) -> Result<Arc<dyn Connector>> {
        let host = host(&connection.url).ok_or_else(|| {
            Error::Other(format!(
                "not an https:// GitHub URL: {:?} (tokens are only sent over HTTPS)",
                connection.url
            ))
        })?;
        let base = api_base(&host);
        let token = |usage| match connection.auth {
            Auth::None => Ok(None),
            Auth::Token => secrets
                .token(&connection.id, usage)
                .map(|token| Some(Authorization::Bearer(token)))
                .ok_or_else(|| Error::Unauthorized(format!("no token stored for {:?}", connection.id))),
        };
        let (read_token, write_token) = (token(TokenUse::Read)?, token(TokenUse::Write)?);
        let apart = read_token != write_token;
        let web = Http::new(&format!("https://{host}"), read_token.clone())?;
        let read = Http::new(&base, read_token)?;
        let write = Http::new(&base, write_token)?;
        let connector = GitHubConnector::new(&connection.id, &host, Arc::new(read), Arc::new(write)).web(Arc::new(web));
        let connector = if apart {
            connector.write_token_apart()
        } else {
            connector
        };
        Ok(Arc::new(match connection.auth {
            Auth::Token => connector,
            Auth::None => connector.without_account(),
        }))
    }

    fn writes(&self) -> bool {
        true
    }

    fn login_cli(&self, url: &str) -> Option<LoginCli> {
        let host = host(url)?;
        Some(LoginCli {
            program: "gh",
            token_args: ["auth", "token", "--hostname"]
                .into_iter()
                .map(str::to_owned)
                .chain([host])
                .collect(),
        })
    }

    fn git_access(&self, connection: &ConnectionConfig) -> Option<GitAccess> {
        Some(GitAccess {
            base_url: format!("https://{}/", host(&connection.url)?),
            // A token is the password of any user name; this one also suits GitHub Apps' tokens.
            username: "x-access-token",
            change_refs: "refs/pull",
        })
    }

    /// Searches of the user's open pull requests and issues (#420).
    fn default_views(&self) -> &'static [DefaultView] {
        &[
            DefaultView {
                id: "my_pull_requests",
                name: "Open PRs I wrote",
                feed: search::FEED,
                options: &[(search::QUERY, "is:open is:pr author:@me archived:false")],
            },
            DefaultView {
                id: "review_requested",
                name: "Open PRs I'm asked to review",
                feed: search::FEED,
                options: &[(search::QUERY, "is:open is:pr review-requested:@me archived:false")],
            },
            DefaultView {
                id: "assigned_issues",
                name: "Open issues assigned to me",
                feed: search::FEED,
                options: &[(search::QUERY, "is:open is:issue assignee:@me archived:false")],
            },
        ]
    }

    fn feed_options(&self, feed: &str) -> &'static [&'static str] {
        match feed {
            notifications::FEED => &["days"],
            projects::FEED => &["owner", "number", "status_field"],
            search::FEED => &[search::QUERY],
            _ => &[],
        }
    }

    fn parse_link(&self, text: &str) -> Option<ItemLink> {
        links::parse(text)
    }

    fn file_anchor(&self, path: &str) -> Option<String> {
        Some(links::file_anchor(path))
    }
}

/// One GitHub connection: github.com or an Enterprise server.
pub struct GitHubConnector {
    connection: String,
    host: String,
    read: Arc<dyn Transport>,
    write: Arc<dyn Transport>,
    /// Its web host's (`https://github.com`), with the read token: the files users attach
    /// ([`Connector::attachment`]). The API's own on an Enterprise Server, served there too.
    web: Arc<dyn Transport>,
    /// It reads with a token (not public data only, `auth = "none"`).
    signed_in: bool,
    /// Who the user is, and their teams.
    me: me::Whoami,
    /// It writes with a token other than the one it reads with.
    write_apart: bool,
}

impl std::fmt::Debug for GitHubConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubConnector")
            .field("connection", &self.connection)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl GitHubConnector {
    /// A connector for `connection` on `host` (`github.com`), reading through `read` and writing
    /// through `write`.
    #[must_use]
    pub fn new(connection: &str, host: &str, read: Arc<dyn Transport>, write: Arc<dyn Transport>) -> Self {
        Self {
            connection: connection.to_owned(),
            host: host.to_owned(),
            web: Arc::clone(&read),
            read,
            write,
            signed_in: true,
            me: me::Whoami::default(),
            write_apart: false,
        }
    }

    /// The same, writing with a token of its own: it may be another account's, so what the
    /// read token's account may do (push) says nothing of the writes.
    #[must_use]
    pub fn write_token_apart(self) -> Self {
        Self {
            write_apart: true,
            ..self
        }
    }

    /// The same, reading the files users attach on the web host through `web`
    /// ([`Connector::attachment`]): github.com's web host is not its API's.
    #[must_use]
    pub fn web(self, web: Arc<dyn Transport>) -> Self {
        Self { web, ..self }
    }

    /// The same, reading public data only (`auth = "none"`): there is no account to ask about.
    #[must_use]
    pub fn without_account(self) -> Self {
        Self {
            signed_in: false,
            ..self
        }
    }

    /// Who the user is (asked once); public data only has no user.
    async fn me(&self) -> Result<Arc<me::Me>> {
        if !self.signed_in {
            return Err(Error::Unauthorized(
                "no account: public data only (auth = \"none\")".to_owned(),
            ));
        }
        self.me.get(self.read.as_ref()).await
    }

    /// Where GraphQL is: next to REST on github.com and Enterprise Cloud, at `/api/graphql` on
    /// an Enterprise Server (same origin as REST, so credentials go nowhere else).
    fn graphql(&self) -> String {
        if is_github_host(&self.host) {
            "/graphql".to_owned()
        } else {
            format!("https://{}/api/graphql", self.host)
        }
    }
}

impl Connector for GitHubConnector {
    fn picture<'a>(&'a self, url: &'a str, etag: Option<&'a str>) -> Option<BoxFuture<'a, Result<Response>>> {
        // Its API's host: github.com's is `api.github.com`, an Enterprise server's its own.
        let host = gargouille_source::http::authority(&api_base(&self.host))?;
        gargouille_source::http::picture(self.read.as_ref(), &host, url, etag)
    }

    fn attachment<'a>(&'a self, url: &'a str, max_body: usize) -> Option<BoxFuture<'a, Result<Response>>> {
        // On its web host, read with its token; it redirects to a signed URL on a storage host
        // (`private-user-images.githubusercontent.com`), handed back to be read without it.
        // Its normalised URL, the one whose path was checked; sent once polled.
        let url = attachment(url, &self.host)?;
        Some(Box::pin(async move {
            self.web
                .send(Request::get(url).max_body(max_body).redirect_back())
                .await
        }))
    }

    fn account(&self) -> BoxFuture<'_, Result<Account>> {
        Box::pin(async move {
            if !self.signed_in {
                // Asking who it is would be refused (401): there is nobody to ask about.
                return Err(Error::Unauthorized(
                    "no account: public data only (auth = \"none\")".to_owned(),
                ));
            }
            let response = self.read.send(Request::get("/user")).await?;
            let user: api::User = response.json()?;
            Ok(account(user.login, &response))
        })
    }

    fn login(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move { Ok(self.me().await?.login.clone()) })
    }

    fn poll<'a>(
        &'a self,
        feed: &'a FeedConfig,
        state: &'a FeedState,
        report: &'a dyn PollReport,
    ) -> BoxFuture<'a, Result<Poll>> {
        Box::pin(async move {
            match feed.kind.as_str() {
                notifications::FEED => notifications::poll(self, feed, state, report).await,
                projects::FEED => projects::poll(self, feed, state, report).await,
                search::FEED => search::poll(self, feed, state, report).await,
                other => Err(Error::Other(format!("GitHub has no {other:?} feed"))),
            }
        })
    }

    fn live_checks<'a>(
        &'a self,
        key: &'a ItemKey,
        checks: &'a [gargouille_model::Check],
        cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<gargouille_model::Check>>>> {
        Box::pin(async move {
            match key.item() {
                ItemRef::Change(_) => details::live_checks(self.read.as_ref(), key.path(), checks, cached).await,
                _ => Err(Error::Unsupported),
            }
        })
    }

    fn details<'a>(
        &'a self,
        key: &'a ItemKey,
        cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<Section>>>> {
        Box::pin(async move {
            match key.item() {
                ItemRef::Change(number) => {
                    let mut read = details::pull_request(self, key.path(), *number, cached).await?;
                    if self.write_apart
                        && let Fetched::Fresh { value, .. } = &mut read
                    {
                        for section in value {
                            if let Section::Merge(merge) = section {
                                merge.can_push = None;
                            }
                        }
                    }
                    Ok(read)
                }
                ItemRef::Issue(number) => details::issue(self, key.path(), *number, cached).await,
                ItemRef::Stack(number) if gargouille_source::is_safe_path(key.path(), 2..=2) => {
                    stacks::details(self, key.path(), *number, cached).await
                }
                ItemRef::Stack(_) | ItemRef::Ticket(_) => Err(Error::Unsupported),
            }
        })
    }

    fn changes<'a>(
        &'a self,
        key: &'a ItemKey,
        range: &'a gargouille_model::ChangeRange,
    ) -> BoxFuture<'a, Result<gargouille_model::Changes>> {
        Box::pin(async move {
            match key.item() {
                ItemRef::Change(number) if gargouille_source::is_safe_path(key.path(), 2..=2) => {
                    review::changes(self, key.path(), *number, range).await
                }
                _ => Err(Error::Unsupported),
            }
        })
    }

    fn reads_in_background(&self, item: &Item, care: Option<Care>) -> bool {
        let open = matches!(item.state, ItemState::Open | ItemState::Draft);
        item.item_type == ItemType::PullRequest && open && care == Some(Care::NeedsMe)
    }

    fn live(&self, _key: &ItemKey, sections: &[Section]) -> Option<LiveSpec> {
        let running = sections.iter().any(|section| {
            matches!(section, Section::Checks(checks) if checks.iter().any(|check| check.status != CheckStatus::Completed))
        });
        if running {
            return Some(LiveSpec { every: LIVE_EVERY });
        }
        // A stack's are read with it, whole (`live_checks` has none of its own).
        sections
            .iter()
            .any(|section| matches!(section, Section::Stack(stack) if stacks::running(stack)))
            .then_some(LiveSpec {
                every: STACK_LIVE_EVERY,
            })
    }

    fn people<'a>(&'a self, item: &'a ItemKey, text: &'a str) -> BoxFuture<'a, Result<Vec<gargouille_source::Person>>> {
        Box::pin(people::people(self, item, text))
    }

    /// `If-None-Match` on `/pulls/{n}` for a change, `/issues/{n}` for an issue: a 304 is free.
    fn item<'a>(&'a self, key: &'a ItemKey, cached: Option<&'a Validator>) -> BoxFuture<'a, Result<Fetched<Item>>> {
        Box::pin(async move { self.read_item_if(key, cached).await?.ok_or(Error::NotFound) })
    }

    fn lookup<'a>(&'a self, query: &'a Lookup) -> BoxFuture<'a, Result<Vec<Item>>> {
        Box::pin(async move {
            match query {
                Lookup::Reference(key) => self.read_item(key).await,
                Lookup::Search(said) => search::lookup(self, said).await,
            }
        })
    }

    /// `GET /user/repos`: those the user owns, collaborates on or reaches through an
    /// organization, the most recently pushed first; ten pages of 100 at most.
    fn repositories(&self) -> BoxFuture<'_, Result<Vec<gargouille_source::Repository>>> {
        Box::pin(async move {
            if !self.signed_in {
                return Err(Error::Unsupported);
            }
            let listed = |page: Vec<api::OwnRepository>| {
                page.into_iter().map(|repository| gargouille_source::Repository {
                    path: repository.full_name,
                    clone_url: repository.clone_url,
                    default_branch: repository.default_branch,
                })
            };
            let mut response = self
                .read
                .send(
                    Request::get("/user/repos")
                        .query("per_page", "100")
                        .query("sort", "pushed"),
                )
                .await?;
            let mut all: Vec<_> = listed(response.json()?).collect();
            for _ in 1..REPOSITORY_PAGES {
                let Some(next) = response.next_page() else { break };
                response = self.read.send(Request::get(next)).await?;
                all.extend(listed(response.json()?));
            }
            Ok(all)
        })
    }

    fn open_change<'a>(&'a self, repository: &'a str, change: &'a ChangeRequest) -> BoxFuture<'a, Result<Item>> {
        Box::pin(async move {
            let pull: api::PullSummary = self
                .write
                .send(
                    Request::new(Method::Post, format!("/repos/{repository}/pulls")).json(serde_json::json!({
                        "title": change.title,
                        "body": change.body,
                        "head": change.head,
                        "base": change.base,
                    })),
                )
                .await?
                .json()?;
            Ok(self.pull_item(repository, pull))
        })
    }

    fn actions(&self, item: &Item, sections: &[Section]) -> Vec<Action> {
        writes::actions(item, sections)
    }

    fn perform<'a>(&'a self, target: &'a Target, action: &'a Action) -> BoxFuture<'a, Result<Receipt>> {
        Box::pin(writes::perform(self, target, action))
    }
}

impl GitHubConnector {
    /// Item `key`, read from its own endpoint: an issue's number may be a pull request's or a
    /// stack's, read as one then. Nothing when it is not there, or not of this connection's host.
    async fn read_item(&self, key: &ItemKey) -> Result<Vec<Item>> {
        let mut read = self.read_item_if(key, None).await?;
        // A text names a stack as it does an issue, and the issue's endpoint does not know it. An
        // Enterprise Server has no stacks: nothing more is asked of it.
        if read.is_none()
            && is_github_host(&self.host)
            && let ItemRef::Issue(number) = *key.item()
        {
            let stack = ItemKey::stack(key.kind(), key.host(), key.path(), number);
            read = self.read_item_if(&stack, None).await?;
        }
        Ok(match read {
            Some(Fetched::Fresh { value, .. }) => vec![value],
            Some(Fetched::Unchanged) | None => Vec::new(),
        })
    }

    /// The same, conditionally on `cached` (the `ETag` of its endpoint's previous answer): a 304
    /// is [`Fetched::Unchanged`]. `None` when it is not there, or not of this connection's host.
    async fn read_item_if(&self, key: &ItemKey, cached: Option<&Validator>) -> Result<Option<Fetched<Item>>> {
        let (ItemRef::Change(number) | ItemRef::Issue(number) | ItemRef::Stack(number)) = *key.item() else {
            return Ok(None);
        };
        // The key may come from untrusted text: `owner/repo`, nothing that leaves it.
        if key.kind() != KIND || key.host() != self.host || !gargouille_source::is_safe_path(key.path(), 2..=2) {
            return Ok(None);
        }
        let repository = key.path();
        let mut etag = cached.map(|cached| cached.0.clone());
        if matches!(key.item(), ItemRef::Stack(_)) {
            let Some(response) = self.read_subject(stacks::path(repository, number), etag).await? else {
                return Ok(None);
            };
            if response.not_modified() {
                return Ok(Some(Fetched::Unchanged));
            }
            let item = stacks::item(self, repository, &response.json()?);
            return Ok(Some(fresh(item, &response)));
        }
        if matches!(key.item(), ItemRef::Issue(_)) {
            let Some(response) = self
                .read_subject(format!("/repos/{repository}/issues/{number}"), etag.take())
                .await?
            else {
                return Ok(None);
            };
            if response.not_modified() {
                return Ok(Some(Fetched::Unchanged));
            }
            let issue: api::Issue = response.json()?;
            if issue.pull_request.is_none() {
                let item = notifications::subject_item(self, key.clone(), ItemType::Issue, &issue, Timestamp(0));
                return Ok(Some(fresh(item, &response)));
            }
            // A pull request: read as one, unconditionally (the ETag was the issue endpoint's).
        }
        let Some(response) = self
            .read_subject(format!("/repos/{repository}/pulls/{number}"), etag)
            .await?
        else {
            return Ok(None);
        };
        if response.not_modified() {
            return Ok(Some(Fetched::Unchanged));
        }
        let pull: api::Issue = response.json()?;
        let key = ItemKey::change(KIND, &self.host, repository, number);
        let item = notifications::subject_item(self, key, ItemType::PullRequest, &pull, Timestamp(0));
        Ok(Some(fresh(item, &response)))
    }

    /// The answer at `path`, conditionally on `etag`; `None` when it is not there.
    async fn read_subject(&self, path: String, etag: Option<String>) -> Result<Option<Response>> {
        match self.read.send(Request::get(path).etag(etag)).await {
            Ok(response) => Ok(Some(response)),
            Err(Error::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The item of pull request `pull` of `repository`.
    fn pull_item(&self, repository: &str, pull: api::PullSummary) -> Item {
        let state = api::pull_state(&pull.state, pull.draft, pull.merged_at.is_some());
        Item {
            key: ItemKey::change(KIND, &self.host, repository, pull.number),
            connection: self.connection.clone(),
            item_type: ItemType::PullRequest,
            title: pull.title,
            state,
            url: pull.html_url,
            author: pull.user.as_ref().map(|user| user.login.clone()),
            author_is_bot: pull.user.as_ref().is_some_and(api::User::is_bot),
            author_avatar: pull.user.as_ref().and_then(|user| user.avatar_url.clone()),
            created_at: pull.created_at.as_deref().and_then(Timestamp::parse),
            updated_at: Timestamp::parse(&pull.updated_at).unwrap_or(Timestamp(0)),
            labels: pull
                .labels
                .into_iter()
                .map(|label| Label {
                    name: label.name,
                    color: label.color,
                })
                .collect(),
            stack: None,
            ext: None,
        }
    }
}

/// `item`, read in `response`, with the `ETag` it came with.
fn fresh(item: Item, response: &Response) -> Fetched<Item> {
    Fetched::Fresh {
        value: item,
        validator: response.etag().map(|etag| Validator(etag.to_owned())),
    }
}

/// The host of an `https://` connection URL, in lower case: `https://GitHub.com` gives
/// `github.com`.
fn host(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let host = rest.split('/').next()?.to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// `url`, normalised, when it is a file a user attached on `host` (a connection's web host): an
/// image or a file dropped in a description or a comment,
/// `https://github.com/user-attachments/assets/<id>` (or `/files/<id>/<name>`), over HTTPS on
/// that host and port only, its path read after its dot segments are resolved
/// ([`path_on_host`](gargouille_source::http::path_on_host)).
fn attachment(url: &str, host: &str) -> Option<String> {
    let (url, segments) = gargouille_source::http::path_on_host(url, host)?;
    let kind = segments.get(1).map(String::as_str);
    (segments.len() >= 3 && segments[0] == "user-attachments" && matches!(kind, Some("assets" | "files")))
        .then_some(url)
}

/// Whether `host` is GitHub whatever the configuration: github.com, or GitHub Enterprise Cloud.
fn is_github_host(host: &str) -> bool {
    host == "github.com" || host.ends_with(".ghe.com")
}

/// The REST API of a host: `api.github.com`, `api.<tenant>.ghe.com` for Enterprise Cloud with
/// data residency, `/api/v3` on an Enterprise Server.
fn api_base(host: &str) -> String {
    if host == "github.com" || host.ends_with(".ghe.com") {
        format!("https://api.{host}")
    } else {
        format!("https://{host}/api/v3")
    }
}

/// Who a token is and what it may do, from its `GET /user`: a classic token lists its scopes in
/// `X-OAuth-Scopes` (possibly none), a fine-grained one sends no such header.
fn account(login: String, response: &gargouille_source::http::Response) -> Account {
    if response.header("x-oauth-scopes").is_none() {
        return Account {
            login,
            scopes: Scopes::FineGrained,
            // GitHub's notifications API refuses fine-grained tokens, whatever they are given.
            cannot_read: vec![FeedLimit {
                feed: notifications::FEED.to_owned(),
                why: "GitHub notifications need a classic token or your gh login".to_owned(),
            }],
            missing_to_read: Vec::new(),
            missing_to_write: Vec::new(),
        };
    }
    let listed = scopes(response);
    let has = |wanted: &[&str]| listed.iter().any(|scope| wanted.contains(&scope.as_str()));
    // Notifications need `notifications` (or `repo`). Acting needs `repo` (`public_repo` for
    // public repositories only), and marking done deletes a notification's thread: `notifications`
    // too, which `repo` covers.
    let missing = |wanted: &[&str], name: &str| if has(wanted) { Vec::new() } else { vec![name.to_owned()] };
    let missing_to_write = if has(&["public_repo"]) {
        missing(&["notifications", "repo"], "notifications")
    } else {
        missing(&["repo"], "repo")
    };
    Account {
        login,
        cannot_read: Vec::new(),
        missing_to_read: missing(&["notifications", "repo"], "notifications"),
        missing_to_write,
        scopes: Scopes::Listed(listed),
    }
}

/// The scopes a classic token lists (none for a fine-grained token).
fn scopes(response: &gargouille_source::http::Response) -> Vec<String> {
    response
        .header("x-oauth-scopes")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
        .collect()
}
