//! Jira, Cloud or Server and Data Center, as a source kind: JQL, saved-filter and board feeds, the
//! notifications (the bell, Jira Cloud with an account, experimental), ticket details as sections,
//! a comment posted with an account. Public projects work without an account (`auth = "none"`).
//!
//! Cloud (`*.atlassian.net`) speaks REST v3 and authenticates with an email and an API token
//! (`email` on the connection); Server and Data Center speak v2 and take a personal access token.

mod api;
mod details;
mod feeds;
mod links;
mod notifications;
mod people;
#[cfg(test)]
mod tests;
mod text;

mod references;

use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use gargouille_model::{Action, Item, ItemKey, ItemLink, ItemRef, Section, Timestamp};
use gargouille_source::http::{Authorization, Http, Method, Request, Response, Transport};
use gargouille_source::{
    Account, Auth, ConnectionConfig, Connector, DefaultView, Error, FeedConfig, FeedKind, FeedState, Fetched, Poll,
    PollReport, Receipt, Result, Secrets, SourceKind, Target, TokenUse, Validator,
};

/// The kind's id, in `sources.toml` and in item keys.
pub const KIND: &str = "jira";

/// How Jira's items are shown: its mark ([Simple Icons](https://simpleicons.org) 15.22.0, CC0,
/// `assets/mark.svg`) and its colours.
pub const IDENTITY: gargouille_model::SourceIdentity = gargouille_model::SourceIdentity {
    id: "jira",
    name: "Jira",
    mark: include_bytes!("../assets/mark.svg"),
    color_light: 0x00_52_CC,
    color_dark: 0x4C_9A_FF,
    reactions: &[],
};

/// The Jira source kind.
#[derive(Debug, Clone, Copy, Default)]
pub struct Jira;

/// Which REST API a site speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// Jira Cloud: REST v3, token-paged search, descriptions as Atlassian Documents.
    Cloud,
    /// Jira Server and Data Center: REST v2, offset-paged search, descriptions as text.
    Server,
}

impl Api {
    fn version(self) -> &'static str {
        match self {
            Self::Cloud => "3",
            Self::Server => "2",
        }
    }
}

impl SourceKind for Jira {
    fn id(&self) -> &'static str {
        KIND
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
                id: feeds::JQL,
                label: "A JQL query",
                board: false,
                event: false,
                experimental: None,
            },
            FeedKind {
                id: feeds::FILTER,
                label: "A saved filter",
                board: false,
                event: false,
                experimental: None,
            },
            FeedKind {
                id: feeds::BOARD,
                label: "A board",
                board: true,
                event: false,
                experimental: None,
            },
            // Last: the settings choose the first, and this one may stop working.
            FeedKind {
                id: notifications::FEED,
                label: "Notifications",
                board: false,
                event: true,
                experimental: Some(notifications::EXPERIMENTAL),
            },
        ]
    }

    fn reads_without_account(&self) -> bool {
        // Public projects are read without signing in.
        true
    }

    fn connection_options(&self) -> &'static [&'static str] {
        // The Atlassian account a Jira Cloud token belongs to.
        &["email"]
    }

    /// The notifications feed is Jira Cloud's, and the account's: not a public connection's.
    fn offers_feed(&self, feed: &str, connection: &ConnectionConfig) -> bool {
        feed != notifications::FEED
            || (connection.auth == Auth::Token && site(&connection.url).is_some_and(|site| api(&site) == Api::Cloud))
    }

    /// JQL queries of the user's open issues and those they reported (#420).
    fn default_views(&self) -> &'static [DefaultView] {
        &[
            DefaultView {
                id: "assigned_open",
                name: "Unresolved, assigned to me",
                feed: feeds::JQL,
                options: &[(
                    "query",
                    "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC",
                )],
            },
            DefaultView {
                id: "reported",
                name: "Reported by me",
                feed: feeds::JQL,
                options: &[("query", "reporter = currentUser() ORDER BY updated DESC")],
            },
        ]
    }

    fn feed_options(&self, feed: &str) -> &'static [&'static str] {
        match feed {
            feeds::JQL => &["query"],
            feeds::FILTER => &["filter"],
            feeds::BOARD => &["board"],
            _ => &[],
        }
    }

    fn connect(&self, connection: &ConnectionConfig, secrets: &dyn Secrets) -> Result<Arc<dyn Connector>> {
        let site = site(&connection.url).ok_or_else(|| {
            Error::Other(format!(
                "not an https:// Jira URL: {:?} (tokens are only sent over HTTPS)",
                connection.url
            ))
        })?;
        let api = api(&site);
        let email = connection.options.get("email").and_then(serde_json::Value::as_str);
        let token = |usage| -> Result<Option<Authorization>> {
            if connection.auth == Auth::None {
                return Ok(None);
            }
            let token = secrets
                .token(&connection.id, usage)
                .ok_or_else(|| Error::Unauthorized(format!("no token stored for {:?}", connection.id)))?;
            Ok(Some(match (api, email) {
                (Api::Cloud, Some(email)) => Authorization::Basic {
                    user: email.to_owned(),
                    password: token,
                },
                (Api::Cloud, None) => {
                    return Err(Error::Other(format!(
                        "Jira Cloud needs the account's email: add `email = \"…\"` to connection {:?}",
                        connection.id
                    )));
                }
                (Api::Server, _) => Authorization::Bearer(token),
            }))
        };
        let base = format!("https://{site}/rest/api/{}", api.version());
        let read = Http::new(&base, token(TokenUse::Read)?)?;
        let write = Http::new(&base, token(TokenUse::Write)?)?;
        Ok(Arc::new(JiraConnector::new(
            &connection.id,
            &site,
            api,
            connection.auth == Auth::Token,
            Arc::new(read),
            Arc::new(write),
        )))
    }

    fn parse_link(&self, text: &str) -> Option<ItemLink> {
        links::parse(text)
    }
}

/// One Jira connection.
pub struct JiraConnector {
    connection: String,
    /// The host and the path Jira is served under: tickets are at `https://<site>/browse/<key>`.
    site: String,
    host: String,
    api: Api,
    /// With an account: it tells which tickets are assigned to you.
    signed_in: bool,
    read: Arc<dyn Transport>,
    write: Arc<dyn Transport>,
    /// The account's id (Cloud) or name (Server), asked once.
    me: Mutex<Option<String>>,
    /// The account's key (Server), asked with [`me`](Self::me): what a ticket's changes name it by.
    me_key: Mutex<Option<String>>,
    /// The site's cloud id, for the notifications feed: asked once.
    cloud_id: Mutex<Option<String>>,
}

impl std::fmt::Debug for JiraConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JiraConnector")
            .field("connection", &self.connection)
            .field("host", &self.host)
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

impl JiraConnector {
    /// A connector for `connection` on `site` (`issues.example.com`, or with the path Jira is
    /// served under), speaking `api`, reading through `read` and writing through `write`;
    /// `signed_in` when it has an account.
    #[must_use]
    pub fn new(
        connection: &str,
        site: &str,
        api: Api,
        signed_in: bool,
        read: Arc<dyn Transport>,
        write: Arc<dyn Transport>,
    ) -> Self {
        Self {
            connection: connection.to_owned(),
            site: site.to_owned(),
            host: site.split('/').next().unwrap_or(site).to_owned(),
            api,
            signed_in,
            read,
            write,
            me: Mutex::default(),
            me_key: Mutex::default(),
            cloud_id: Mutex::default(),
        }
    }

    /// Who the token belongs to; `None` without an account.
    async fn me(&self) -> Result<Option<String>> {
        if !self.signed_in {
            return Ok(None);
        }
        if let Some(me) = self.me.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            return Ok(Some(me));
        }
        let user: api::User = self.read.send(Request::get("/myself")).await?.json()?;
        let id = user.id().map(str::to_owned);
        self.me_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(&user.key);
        self.me.lock().unwrap_or_else(PoisonError::into_inner).clone_from(&id);
        Ok(id)
    }

    /// Everything that names the user: their id (Cloud) or name (Server), and their key (Server);
    /// none without an account.
    async fn my_names(&self) -> Result<Vec<String>> {
        let Some(id) = self.me().await? else {
            return Ok(Vec::new());
        };
        let key = self.me_key.lock().unwrap_or_else(PoisonError::into_inner).clone();
        Ok(std::iter::once(id).chain(key).collect())
    }
}

impl Connector for JiraConnector {
    fn picture<'a>(&'a self, url: &'a str, etag: Option<&'a str>) -> Option<BoxFuture<'a, Result<Response>>> {
        gargouille_source::http::picture(self.read.as_ref(), &self.host, url, etag)
    }

    fn account(&self) -> BoxFuture<'_, Result<Account>> {
        Box::pin(async move {
            if !self.signed_in {
                return Err(Error::Unauthorized(
                    "no account: public projects only (auth = \"none\")".to_owned(),
                ));
            }
            let user: api::User = self.read.send(Request::get("/myself")).await?.json()?;
            Ok(Account {
                login: user.display_name,
                cannot_read: Vec::new(),
                // Jira tokens carry the account's permissions, not scopes.
                scopes: gargouille_source::Scopes::NotListed,
                missing_to_read: Vec::new(),
                missing_to_write: Vec::new(),
            })
        })
    }

    fn poll<'a>(
        &'a self,
        feed: &'a FeedConfig,
        state: &'a FeedState,
        report: &'a dyn PollReport,
    ) -> BoxFuture<'a, Result<Poll>> {
        Box::pin(async move { feeds::poll(self, feed, state, report).await })
    }

    fn details<'a>(
        &'a self,
        key: &'a ItemKey,
        _cached: Option<&'a Validator>,
    ) -> BoxFuture<'a, Result<Fetched<Vec<Section>>>> {
        Box::pin(async move {
            let ItemRef::Ticket(ticket) = key.item() else {
                return Err(Error::Unsupported);
            };
            Ok(Fetched::Fresh {
                value: details::ticket(self, ticket).await?,
                validator: None,
            })
        })
    }

    fn people<'a>(&'a self, item: &'a ItemKey, text: &'a str) -> BoxFuture<'a, Result<Vec<gargouille_source::Person>>> {
        Box::pin(people::people(self, item, text))
    }

    fn lookup<'a>(&'a self, query: &'a gargouille_source::Lookup) -> BoxFuture<'a, Result<Vec<Item>>> {
        Box::pin(async move {
            let key = match query {
                gargouille_source::Lookup::Reference(key) => key,
                gargouille_source::Lookup::Search(said) => return feeds::found(self, said).await,
            };
            match key.item() {
                // The key may come from untrusted text: a ticket's key, nothing else.
                ItemRef::Ticket(ticket) if key.kind() == KIND && key.host() == self.host && is_key(ticket) => {
                    Ok(feeds::ticket(self, ticket).await?.into_iter().collect())
                }
                _ => Ok(Vec::new()),
            }
        })
    }

    /// With an account: a comment, assigning it to me, and each move its workflow offers. A
    /// ticket has no inbox to be done in.
    fn actions(&self, _item: &Item, sections: &[Section]) -> Vec<Action> {
        if !self.signed_in {
            return Vec::new();
        }
        let mut actions = vec![Action::Comment { body: String::new() }, Action::AssignToMe];
        actions.extend(
            sections
                .iter()
                .filter_map(|section| match section {
                    Section::Transitions(transitions) => Some(transitions),
                    _ => None,
                })
                .flatten()
                .map(|transition| Action::Transition {
                    id: transition.id.clone(),
                    to: transition.to.clone(),
                }),
        );
        actions
    }

    fn perform<'a>(&'a self, target: &'a Target, action: &'a Action) -> BoxFuture<'a, Result<Receipt>> {
        Box::pin(async move {
            if !self.signed_in {
                return Err(Error::Unauthorized(
                    "no account: nothing is written (auth = \"none\")".to_owned(),
                ));
            }
            let ItemRef::Ticket(ticket) = target.key.item() else {
                return Err(Error::Unsupported);
            };
            let (request, link) = match action {
                Action::Comment { body } => {
                    if body.trim().is_empty() {
                        return Err(Error::Other("an empty comment is not posted".to_owned()));
                    }
                    let body = match self.api {
                        Api::Cloud => text::document(body),
                        Api::Server => serde_json::Value::String(body.clone()),
                    };
                    let response = self
                        .write
                        .send(
                            Request::new(Method::Post, format!("/issue/{ticket}/comment"))
                                .json(serde_json::json!({ "body": body })),
                        )
                        .await?;
                    let created: api::Created = response.json()?;
                    let link = created
                        .id
                        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
                        .map(|id| format!("https://{}/browse/{ticket}?focusedCommentId={id}", self.site));
                    return Ok(Receipt {
                        link,
                        quota: response.quota(),
                        ..Receipt::default()
                    });
                }
                Action::AssignToMe => {
                    // Whom the write token is: the read token may be another account's, and
                    // what `me` keeps is the feeds' (the read token's).
                    let writer: api::User = self.write.send(Request::get("/myself")).await?.json()?;
                    let me = writer.id().ok_or(Error::NotFound)?.to_owned();
                    let body = match self.api {
                        Api::Cloud => serde_json::json!({ "accountId": me }),
                        Api::Server => serde_json::json!({ "name": me }),
                    };
                    (
                        Request::new(Method::Put, format!("/issue/{ticket}/assignee")).json(body),
                        None,
                    )
                }
                Action::Transition { id, .. } => {
                    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
                        return Err(Error::Other(format!("not a transition: {id:?}")));
                    }
                    (
                        Request::new(Method::Post, format!("/issue/{ticket}/transitions"))
                            .json(serde_json::json!({ "transition": { "id": id } })),
                        None,
                    )
                }
                _ => return Err(Error::Unsupported),
            };
            let response = self.write.send(request).await?;
            Ok(Receipt {
                link,
                quota: response.quota(),
                ..Receipt::default()
            })
        })
    }
}

/// Whether `text` is a ticket key: `OCPBUGS-123`.
fn is_key(text: &str) -> bool {
    let Some((project, number)) = text.rsplit_once('-') else {
        return false;
    };
    project.starts_with(|c: char| c.is_ascii_uppercase())
        && project
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
}

/// The API a site speaks: Jira Cloud's sites are `*.atlassian.net`.
fn api(site: &str) -> Api {
    if site
        .split('/')
        .next()
        .is_some_and(|host| host.ends_with(".atlassian.net"))
    {
        Api::Cloud
    } else {
        Api::Server
    }
}

/// The host, and the path Jira is served under, of an `https://` connection URL, the host in
/// lower case.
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

/// Jira's times: `2026-11-30T10:00:00.000+0000` (no colon in the offset, unlike RFC 3339).
fn time(text: &str) -> Option<Timestamp> {
    Timestamp::parse(text).or_else(|| {
        let (head, offset) = text.split_at(text.len().checked_sub(5)?);
        let colon = offset.starts_with(['+', '-']) && offset[1..].chars().all(|c| c.is_ascii_digit());
        colon.then(|| Timestamp::parse(&format!("{head}{}:{}", &offset[..3], &offset[3..])))?
    })
}
