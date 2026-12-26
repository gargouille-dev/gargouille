//! GitLab, gitlab.com or self-hosted, as a source kind: pending todos, the merge requests that
//! ask for your review, and the open issues and merge requests assigned to you or opened by you
//! as feeds, merge request and issue details as sections, and the writes
//! a click makes: a todo done, a comment, a merge, a rebase, a pipeline retried.
//!
//! Everything goes through the REST API (v4) with the shared HTTP client of `gargouille-source`.
//! A list returns whole merge requests and issues, so a feed costs one request per page.

mod api;
mod details;
mod feeds;
mod links;
mod people;
#[cfg(test)]
mod tests;

mod references;
mod review;
mod uploads;
mod writes;

use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use gargouille_model::{
    Action, Care, CheckStatus, Item, ItemKey, ItemLink, ItemRef, ItemState, ItemType, Reason, Section,
};
use gargouille_source::http::{Authorization, Http, Method, Request, Response, Transport};
use gargouille_source::{
    Account, Auth, ChangeRequest, ConnectionConfig, Connector, DefaultView, Error, FeedConfig, FeedKind, FeedState,
    Fetched, GitAccess, LiveSpec, LoginCli, Lookup, Poll, PollReport, Receipt, Result, Scopes, Secrets, SourceKind,
    Target, TokenUse, Validator,
};

/// The kind's id, in `sources.toml` and in item keys.
pub const KIND: &str = "gitlab";
/// The most segments a project's path has: GitLab nests groups 20 deep, the project under them.
const MAX_DEPTH: usize = 21;

/// How many pages of projects (100 each) the clone picker lists at most.
const PROJECT_PAGES: usize = 10;

/// How often a running pipeline is re-read while a panel shows it.
const LIVE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// GitLab's award emoji offered first, by the names its API gives them. GitLab takes any emoji
/// of its picker; these are the common ones a review gives.
pub const REACTIONS: &[gargouille_model::Reaction] = &[
    gargouille_model::Reaction::new("thumbsup", "👍", "Thumbs up"),
    gargouille_model::Reaction::new("thumbsdown", "👎", "Thumbs down"),
    gargouille_model::Reaction::new("smile", "😄", "Smile"),
    gargouille_model::Reaction::new("tada", "🎉", "Tada"),
    gargouille_model::Reaction::new("confused", "😕", "Confused"),
    gargouille_model::Reaction::new("heart", "❤", "Heart"),
    gargouille_model::Reaction::new("rocket", "🚀", "Rocket"),
    gargouille_model::Reaction::new("eyes", "👀", "Eyes"),
    gargouille_model::Reaction::new("joy", "😂", "Joy"),
    gargouille_model::Reaction::new("clap", "👏", "Clap"),
    gargouille_model::Reaction::new("fire", "🔥", "Fire"),
    gargouille_model::Reaction::new("100", "💯", "Hundred points"),
    gargouille_model::Reaction::new("white_check_mark", "✅", "Check mark"),
];

/// How GitLab's items are shown: its mark ([Simple Icons](https://simpleicons.org) 15.22.0, CC0,
/// `assets/mark.svg`) and its colours.
pub const IDENTITY: gargouille_model::SourceIdentity = gargouille_model::SourceIdentity {
    id: "gitlab",
    name: "GitLab",
    mark: include_bytes!("../assets/mark.svg"),
    color_light: 0xE2_43_29,
    color_dark: 0xFC_6D_26,
    reactions: REACTIONS,
};

/// The GitLab source kind.
#[derive(Debug, Clone, Copy, Default)]
pub struct GitLab;

impl SourceKind for GitLab {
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

    /// `group/project#12` for an issue, `group/project!34` for a merge request.
    fn reference(&self, key: &ItemKey) -> String {
        match key.item() {
            ItemRef::Change(number) => format!("{}!{number}", key.path()),
            _ => gargouille_source::plain_reference(key),
        }
    }

    fn feed_kinds(&self) -> &'static [FeedKind] {
        &[
            FeedKind {
                id: feeds::TODOS,
                label: "To-do items",
                board: false,
                event: true,
                experimental: None,
            },
            FeedKind {
                id: feeds::REVIEW_REQUESTS,
                label: "Merge requests to review",
                board: false,
                event: false,
                experimental: None,
            },
            FeedKind {
                id: feeds::ASSIGNED_ISSUES,
                label: "Issues assigned to you",
                board: false,
                event: false,
                experimental: None,
            },
            FeedKind {
                id: feeds::ASSIGNED_MERGE_REQUESTS,
                label: "Merge requests assigned to you",
                board: false,
                event: false,
                experimental: None,
            },
            FeedKind {
                id: feeds::AUTHORED_MERGE_REQUESTS,
                label: "Merge requests you opened",
                board: false,
                event: false,
                experimental: None,
            },
        ]
    }

    /// The user's own lists: the merge requests they opened, those to review, their issues (#420).
    fn default_views(&self) -> &'static [DefaultView] {
        &[
            DefaultView {
                id: "my_merge_requests",
                name: "Open MRs I wrote",
                feed: feeds::AUTHORED_MERGE_REQUESTS,
                options: &[],
            },
            DefaultView {
                id: "to_review",
                name: "Open MRs I'm asked to review",
                feed: feeds::REVIEW_REQUESTS,
                options: &[],
            },
            DefaultView {
                id: "assigned_issues",
                name: "Open issues assigned to me",
                feed: feeds::ASSIGNED_ISSUES,
                options: &[],
            },
        ]
    }

    fn connect(&self, connection: &ConnectionConfig, secrets: &dyn Secrets) -> Result<Arc<dyn Connector>> {
        Ok(Arc::new(connector(connection, secrets)?))
    }

    fn writes(&self) -> bool {
        true
    }

    fn login_cli(&self, url: &str) -> Option<LoginCli> {
        let host = site(url)?.split('/').next()?.to_owned();
        Some(LoginCli {
            program: "glab",
            token_args: ["config", "get", "token", "--host"]
                .into_iter()
                .map(str::to_owned)
                .chain([host])
                .collect(),
        })
    }

    fn git_access(&self, connection: &ConnectionConfig) -> Option<GitAccess> {
        Some(GitAccess {
            base_url: format!("https://{}/", site(&connection.url)?),
            // GitLab takes any token (personal, project, group, OAuth) as `oauth2`'s password.
            username: "oauth2",
            change_refs: "refs/merge-requests",
        })
    }

    fn parse_link(&self, text: &str) -> Option<ItemLink> {
        links::parse(text)
    }

    fn may_be_on_code(&self, link: &ItemLink) -> bool {
        links::may_be_on_code(link)
    }

    fn file_anchor(&self, path: &str) -> Option<String> {
        Some(links::file_anchor(path))
    }
}

/// One GitLab connection.
pub struct GitLabConnector {
    connection: String,
    host: String,
    /// The path GitLab is served under on its host (`/gitlab`), or none.
    root: String,
    read: Arc<dyn Transport>,
    write: Arc<dyn Transport>,
    /// It reads with a token (not public data only, `auth = "none"`).
    signed_in: bool,
    /// The token's user, asked once (the review requests feed needs it).
    username: Mutex<Option<String>>,
    /// It writes with a token other than the one it reads with.
    write_apart: bool,
}

impl std::fmt::Debug for GitLabConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitLabConnector")
            .field("connection", &self.connection)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl GitLabConnector {
    /// Item `key` (a merge request or an issue), read from its own endpoint. Nothing when it is
    /// not there, or not of this connection's host.
    async fn read_item(&self, key: &ItemKey) -> Result<Vec<Item>> {
        Ok(match self.read_item_if(key, None).await? {
            Some(Fetched::Fresh { value, .. }) => vec![value],
            Some(Fetched::Unchanged) | None => Vec::new(),
        })
    }

    /// The same, conditionally on `cached` (its endpoint's previous `ETag`, weak, sent back as
    /// received): a 304 is [`Fetched::Unchanged`]. `None` when it is not there, or not of this
    /// connection's host.
    async fn read_item_if(&self, key: &ItemKey, cached: Option<&Validator>) -> Result<Option<Fetched<Item>>> {
        let (segment, item_type, iid) = match *key.item() {
            ItemRef::Change(iid) => ("merge_requests", gargouille_model::ItemType::MergeRequest, iid),
            ItemRef::Issue(iid) => ("issues", gargouille_model::ItemType::Issue, iid),
            ItemRef::Ticket(_) | ItemRef::Stack(_) => return Ok(None),
        };
        // The key may come from untrusted text: a project's path (groups nest), no dot segment.
        if key.kind() != KIND || key.host() != self.host || !gargouille_source::is_safe_path(key.path(), 2..=MAX_DEPTH)
        {
            return Ok(None);
        }
        let path = format!("/projects/{}/{segment}/{iid}", project_id(key.path()));
        let request = Request::get(path).etag(cached.map(|cached| cached.0.clone()));
        let response = match self.read.send(request).await {
            Ok(response) => response,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        if response.not_modified() {
            return Ok(Some(Fetched::Unchanged));
        }
        let target: api::Target = response.json()?;
        Ok(Some(Fetched::Fresh {
            value: feeds::item(self, item_type, key.path(), target),
            validator: response.etag().map(|etag| Validator(etag.to_owned())),
        }))
    }

    /// A connector for `connection` on `host` (`gitlab.com`), reading through `read` and writing
    /// through `write`.
    #[must_use]
    pub fn new(connection: &str, host: &str, read: Arc<dyn Transport>, write: Arc<dyn Transport>) -> Self {
        Self {
            connection: connection.to_owned(),
            host: host.to_owned(),
            root: String::new(),
            read,
            write,
            signed_in: true,
            username: Mutex::default(),
            write_apart: false,
        }
    }

    /// The same, writing with a token of its own: it may be another account's, so what the
    /// read token's account may do (run pipelines) is read again with the write token.
    #[must_use]
    pub fn write_token_apart(self) -> Self {
        Self {
            write_apart: true,
            ..self
        }
    }

    /// The same, GitLab served under `root` on its host (`/gitlab`; its web pages, its uploads).
    #[must_use]
    pub fn served_under(self, root: &str) -> Self {
        Self {
            root: root.trim_end_matches('/').to_owned(),
            ..self
        }
    }

    /// The same, reading public data only (`auth = "none"`): there is no account to ask about.
    #[must_use]
    pub fn without_account(self) -> Self {
        Self {
            signed_in: false,
            ..self
        }
    }

    /// Its web site: `https://`, its host, and the path GitLab is served under.
    fn site(&self) -> String {
        format!("https://{}{}", self.host, self.root)
    }

    async fn username(&self) -> Result<String> {
        if let Some(username) = self.username.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            return Ok(username);
        }
        let user: api::User = self.read.send(Request::get("/user")).await?.json()?;
        *self.username.lock().unwrap_or_else(PoisonError::into_inner) = Some(user.username.clone());
        Ok(user.username)
    }
}

impl Connector for GitLabConnector {
    fn picture<'a>(&'a self, url: &'a str, etag: Option<&'a str>) -> Option<BoxFuture<'a, Result<Response>>> {
        gargouille_source::http::picture(self.read.as_ref(), &self.host, url, etag)
    }

    fn attachment<'a>(&'a self, url: &'a str, max_body: usize) -> Option<BoxFuture<'a, Result<Response>>> {
        // Through the API, with the token: the web route takes none. Object storage may answer
        // with a redirect, handed back to be read without it. Sent once polled.
        let path = uploads::api_path(url, &self.host, &self.root)?;
        Some(Box::pin(async move {
            self.read
                .send(Request::get(path).max_body(max_body).redirect_back())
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
            let user: api::User = self.read.send(Request::get("/user")).await?.json()?;
            // The token's own scopes, when it is a personal (or project, group) access token on a
            // GitLab that says them; otherwise what `/user` answered is all there is.
            let token = match self.read.send(Request::get("/personal_access_tokens/self")).await {
                Ok(response) => Some(response.json::<api::Token>()?),
                // The endpoint itself needs `read_api` or `api`: refused for its scope, the token
                // has neither.
                Err(Error::Unauthorized(message)) if message.contains("insufficient_scope") => {
                    return Ok(Account {
                        login: user.username,
                        cannot_read: Vec::new(),
                        scopes: Scopes::NotListed,
                        missing_to_read: vec!["read_api".to_owned()],
                        missing_to_write: vec!["api".to_owned()],
                    });
                }
                Err(Error::NotFound | Error::Unauthorized(_)) => None,
                Err(error) => return Err(error),
            };
            let Some(token) = token else {
                return Ok(Account {
                    login: user.username,
                    cannot_read: Vec::new(),
                    scopes: Scopes::NotListed,
                    missing_to_read: Vec::new(),
                    missing_to_write: Vec::new(),
                });
            };
            let has = |wanted: &[&str]| token.scopes.iter().any(|scope| wanted.contains(&scope.as_str()));
            let missing = |wanted: &[&str], name: &str| if has(wanted) { Vec::new() } else { vec![name.to_owned()] };
            Ok(Account {
                login: user.username,
                cannot_read: Vec::new(),
                missing_to_read: missing(&["read_api", "api"], "read_api"),
                missing_to_write: missing(&["api"], "api"),
                scopes: Scopes::Listed(token.scopes),
            })
        })
    }

    fn login(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(async move {
            if !self.signed_in {
                return Err(Error::Unauthorized(
                    "no account: public data only (auth = \"none\")".to_owned(),
                ));
            }
            self.username().await
        })
    }

    fn poll<'a>(
        &'a self,
        feed: &'a FeedConfig,
        state: &'a FeedState,
        report: &'a dyn PollReport,
    ) -> BoxFuture<'a, Result<Poll>> {
        Box::pin(async move {
            match feed.kind.as_str() {
                feeds::TODOS => feeds::todos(self, state, report).await,
                feeds::REVIEW_REQUESTS => feeds::review_requests(self, state, report).await,
                feeds::ASSIGNED_ISSUES => {
                    feeds::mine(self, state, report, ItemType::Issue, "assigned_to_me", Reason::Assigned).await
                }
                feeds::ASSIGNED_MERGE_REQUESTS => {
                    let assigned = "assigned_to_me";
                    feeds::mine(self, state, report, ItemType::MergeRequest, assigned, Reason::Assigned).await
                }
                feeds::AUTHORED_MERGE_REQUESTS => {
                    let created = "created_by_me";
                    feeds::mine(self, state, report, ItemType::MergeRequest, created, Reason::Author).await
                }
                other => Err(Error::Other(format!("GitLab has no {other:?} feed"))),
            }
        })
    }

    fn live_checks<'a>(
        &'a self,
        key: &'a ItemKey,
        checks: &'a [gargouille_model::Check],
        _cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<gargouille_model::Check>>>> {
        Box::pin(async move {
            match key.item() {
                ItemRef::Change(_) => details::live_checks(self.read.as_ref(), key.path(), checks).await,
                _ => Err(Error::Unsupported),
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
                ItemRef::Change(iid) if gargouille_source::is_safe_path(key.path(), 2..=MAX_DEPTH) => {
                    review::changes(self.read.as_ref(), key.path(), *iid, range).await
                }
                _ => Err(Error::Unsupported),
            }
        })
    }

    /// `If-None-Match` on the merge request or issue, then on its notes' first page: two 304s
    /// are [`Fetched::Unchanged`], else the whole is read (see `details::start`).
    fn details<'a>(
        &'a self,
        key: &'a ItemKey,
        cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<Section>>>> {
        Box::pin(async move {
            let base = match key.item() {
                ItemRef::Change(iid) => details::merge_request_path(key.path(), *iid),
                ItemRef::Issue(iid) => details::issue_path(key.path(), *iid),
                ItemRef::Ticket(_) | ItemRef::Stack(_) => return Err(Error::Unsupported),
            };
            let Some(start) = details::start(self.read.as_ref(), &base, cached).await? else {
                return Ok(Fetched::Unchanged);
            };
            // Which reviews and events are the user's; without an account (public data), none.
            let me = if self.signed_in {
                Some(self.username().await?)
            } else {
                None
            };
            let (sections, validator) = match key.item() {
                ItemRef::Change(iid) => {
                    let write = (self.write_apart && self.signed_in).then_some(self.write.as_ref());
                    let me = me.as_deref();
                    details::merge_request(self.read.as_ref(), write, key.path(), *iid, me, start).await?
                }
                ItemRef::Issue(iid) => {
                    details::issue(self.read.as_ref(), &self.host, key.path(), *iid, me.as_deref(), start).await?
                }
                ItemRef::Ticket(_) | ItemRef::Stack(_) => return Err(Error::Unsupported),
            };
            // Its uploads, written relative to the project, absolute: shown and read as images.
            let (site, project) = (self.site(), key.path());
            let sections = sections
                .into_iter()
                .map(|section| match section {
                    Section::Description(text) => Section::Description(uploads::absolute(&text, &site, project)),
                    Section::Discussion(mut discussion) => {
                        for comment in &mut discussion.comments {
                            comment.body = uploads::absolute(&comment.body, &site, project);
                        }
                        Section::Discussion(discussion)
                    }
                    section => section,
                })
                .collect();
            Ok(Fetched::Fresh {
                value: sections,
                validator,
            })
        })
    }

    fn reads_in_background(&self, item: &Item, care: Option<Care>) -> bool {
        // Even unchanged, a read costs two requests (the item's and its notes' 304s count against
        // GitLab's rate limit), and a changed one all of its own: only a merge request, whose
        // approvals the rules read, is read in the background.
        let open = matches!(item.state, ItemState::Open | ItemState::Draft);
        item.item_type == ItemType::MergeRequest && open && care == Some(Care::NeedsMe)
    }

    fn live(&self, _key: &ItemKey, sections: &[Section]) -> Option<LiveSpec> {
        let running = sections.iter().any(|section| {
            matches!(section, Section::Checks(checks) if checks.iter().any(|check| check.status != CheckStatus::Completed))
        });
        running.then_some(LiveSpec { every: LIVE_EVERY })
    }

    fn people<'a>(&'a self, item: &'a ItemKey, text: &'a str) -> BoxFuture<'a, Result<Vec<gargouille_source::Person>>> {
        Box::pin(people::people(self, item, text))
    }

    /// `If-None-Match` on `/merge_requests|issues/{iid}`, the weak `ETag` sent back as received
    /// (any other form gets a 200). A 304 still counts against the quota.
    fn item<'a>(&'a self, key: &'a ItemKey, cached: Option<&'a Validator>) -> BoxFuture<'a, Result<Fetched<Item>>> {
        Box::pin(async move { self.read_item_if(key, cached).await?.ok_or(Error::NotFound) })
    }

    fn lookup<'a>(&'a self, query: &'a Lookup) -> BoxFuture<'a, Result<Vec<Item>>> {
        Box::pin(async move {
            match query {
                Lookup::Reference(key) => self.read_item(key).await,
                Lookup::Search(said) => feeds::search(self, said).await,
            }
        })
    }

    /// `GET /projects?membership=true`: the projects the user is a member of, the most recently
    /// active first; ten pages of 100 at most.
    fn repositories(&self) -> BoxFuture<'_, Result<Vec<gargouille_source::Repository>>> {
        Box::pin(async move {
            if !self.signed_in {
                return Err(Error::Unsupported);
            }
            let listed = |page: Vec<api::MemberProject>| {
                page.into_iter().map(|project| gargouille_source::Repository {
                    path: project.path_with_namespace,
                    clone_url: project.http_url_to_repo,
                    default_branch: project.default_branch,
                })
            };
            let mut response = self
                .read
                .send(
                    Request::get("/projects")
                        .query("membership", "true")
                        .query("simple", "true")
                        .query("per_page", "100")
                        .query("order_by", "last_activity_at"),
                )
                .await?;
            let mut all: Vec<_> = listed(response.json()?).collect();
            for _ in 1..PROJECT_PAGES {
                let Some(next) = response.next_page() else { break };
                response = self.read.send(Request::get(next)).await?;
                all.extend(listed(response.json()?));
            }
            Ok(all)
        })
    }

    fn open_change<'a>(&'a self, repository: &'a str, change: &'a ChangeRequest) -> BoxFuture<'a, Result<Item>> {
        Box::pin(async move {
            let request: api::Target = self
                .write
                .send(
                    Request::new(
                        Method::Post,
                        format!("/projects/{}/merge_requests", project_id(repository)),
                    )
                    .json(serde_json::json!({
                        "source_branch": change.head,
                        "target_branch": change.base,
                        "title": change.title,
                        "description": change.body,
                    })),
                )
                .await?
                .json()?;
            Ok(feeds::item(
                self,
                gargouille_model::ItemType::MergeRequest,
                repository,
                request,
            ))
        })
    }

    fn actions(&self, item: &Item, sections: &[Section]) -> Vec<Action> {
        writes::actions(item, sections)
    }

    fn perform<'a>(&'a self, target: &'a Target, action: &'a Action) -> BoxFuture<'a, Result<Receipt>> {
        Box::pin(writes::perform(self, target, action))
    }
}

/// The connector of `connection`, its tokens from `secrets`: a write token of its own is read
/// apart.
fn connector(connection: &ConnectionConfig, secrets: &dyn Secrets) -> Result<GitLabConnector> {
    let site = site(&connection.url).ok_or_else(|| {
        Error::Other(format!(
            "not an https:// GitLab URL: {:?} (tokens are only sent over HTTPS)",
            connection.url
        ))
    })?;
    let base = format!("https://{site}/api/v4");
    let token = |usage| match connection.auth {
        Auth::None => Ok(None),
        Auth::Token => secrets
            .token(&connection.id, usage)
            .map(|token| {
                Some(Authorization::Header {
                    name: "PRIVATE-TOKEN".to_owned(),
                    value: token,
                })
            })
            .ok_or_else(|| Error::Unauthorized(format!("no token stored for {:?}", connection.id))),
    };
    let (read_token, write_token) = (token(TokenUse::Read)?, token(TokenUse::Write)?);
    let apart = read_token != write_token;
    let read = Http::new(&base, read_token)?;
    let write = Http::new(&base, write_token)?;
    let (host, root) = site
        .split_once('/')
        .map_or((site.as_str(), ""), |(host, root)| (host, root));
    let connector =
        GitLabConnector::new(&connection.id, host, Arc::new(read), Arc::new(write)).served_under(&if root.is_empty() {
            String::new()
        } else {
            format!("/{root}")
        });
    let connector = if apart {
        connector.write_token_apart()
    } else {
        connector
    };
    Ok(match connection.auth {
        Auth::Token => connector,
        Auth::None => connector.without_account(),
    })
}

/// The host, and the path GitLab is served under, of an `https://` connection URL, in lower
/// case: `https://GitLab.example.com/gitlab/` gives `gitlab.example.com/gitlab`.
fn site(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?.trim_end_matches('/');
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.is_empty() {
        return None;
    }
    let host = host.to_ascii_lowercase();
    Some(if path.is_empty() {
        host
    } else {
        format!("{host}/{path}")
    })
}

/// The API's path of a project: `group/sub/app` gives `group%2Fsub%2Fapp`.
fn project_id(path: &str) -> String {
    path.replace('/', "%2F")
}
