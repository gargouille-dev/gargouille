//! A pull request's changes for its review: its commits, the files of a range of them with
//! their patches, and its review threads (GraphQL: REST says nothing of resolved threads).

use gargouille_model::{
    ChangeCommit, ChangeRange, ChangedFile, Changes, Comment, FileStatus, FilesLeftOut, ReviewThread, Side, Timestamp,
    bound_patches, is_commit_id,
};
use gargouille_source::http::{Method, Request, Response, Transport};
use gargouille_source::{Error, Result};
use serde::Deserialize;

use crate::GitHubConnector;
use crate::api::null_as_default;

/// Pages of 100 files read at most: 1 000 files (GitHub lists 3 000 at most).
const FILE_PAGES: usize = 10;
/// Pages of 100 commits read at most (GitHub lists 250 at most).
const COMMIT_PAGES: usize = 3;
/// Pages of 100 threads read at most.
const THREAD_PAGES: usize = 10;

const THREADS: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id isResolved isOutdated path line startLine diffSide
          comments(first: 100) { nodes { id fullDatabaseId author { login avatarUrl __typename } body createdAt } }
        }
      }
    }
  }
}";

/// The changes of pull request `number` of `repository` over `range`.
pub(crate) async fn changes(
    connector: &GitHubConnector,
    repository: &str,
    number: u64,
    range: &ChangeRange,
) -> Result<Changes> {
    if let ChangeRange::Commits { first, last } = range
        && !(is_commit_id(first) && is_commit_id(last))
    {
        return Err(Error::Other("not a commit id".to_owned()));
    }
    let transport = connector.read.as_ref();
    let base = format!("/repos/{repository}");
    let (pull, (commits, _), threads) = futures::try_join!(
        get::<Pull>(transport, Request::get(format!("{base}/pulls/{number}"))),
        pages::<CommitEntry>(
            transport,
            Request::get(format!("{base}/pulls/{number}/commits")).query("per_page", "100"),
            COMMIT_PAGES,
        ),
        threads(connector, repository, number),
    )?;
    let (from, (files, more)) = match range {
        ChangeRange::All => (
            pull.base.sha.clone(),
            pages::<File>(
                transport,
                Request::get(format!("{base}/pulls/{number}/files")).query("per_page", "100"),
                FILE_PAGES,
            )
            .await?,
        ),
        ChangeRange::Commits { first, last } => {
            let at = |sha: &str| commits.iter().position(|commit| commit.sha == sha);
            let (Some(from), Some(to)) = (at(first), at(last)) else {
                return Err(Error::NotFound);
            };
            if from > to {
                return Err(Error::Other("the first commit comes after the last".to_owned()));
            }
            // The first commit's parent, as the source said it: a commit id, or none (a root
            // commit, reviewed alone).
            let parent = match commits[from].parents.first() {
                Some(parent) if is_commit_id(&parent.sha) => Some(parent.sha.clone()),
                Some(_) => return Err(Error::NotFound),
                None => None,
            };
            let compared = if first == last {
                get::<Compared>(transport, Request::get(format!("{base}/commits/{first}"))).await?
            } else {
                let parent = parent.as_deref().ok_or(Error::NotFound)?;
                get::<Compared>(transport, Request::get(format!("{base}/compare/{parent}...{last}"))).await?
            };
            // One answer lists 300 files at most: as many may be all of them, or not.
            let more = compared.files.len() >= 300;
            (parent.unwrap_or_default(), (compared.files, more))
        }
    };
    let read = files.len();
    let mut files: Vec<ChangedFile> = files.into_iter().map(File::changed).collect();
    bound_patches(&mut files);
    // The pull request's count is all of its files: a range's own count is not known.
    let total = u32::try_from(pull.changed_files)
        .ok()
        .filter(|_| *range == ChangeRange::All);
    let files_left_out = more.then(|| FilesLeftOut {
        total: total.filter(|&total| usize::try_from(total).is_ok_and(|total| total > read)),
    });
    Ok(Changes {
        base: from,
        head: pull.head.sha,
        commits: commits.into_iter().map(CommitEntry::commit).collect(),
        files,
        threads,
        files_left_out,
    })
}

async fn get<T: serde::de::DeserializeOwned>(transport: &dyn Transport, request: Request) -> Result<T> {
    transport.send(request).await?.json()
}

/// The entries of up to `max` pages of a list, and whether more pages follow.
async fn pages<T: serde::de::DeserializeOwned>(
    transport: &dyn Transport,
    first: Request,
    max: usize,
) -> Result<(Vec<T>, bool)> {
    let mut response: Response = transport.send(first).await?;
    let mut all: Vec<T> = response.json()?;
    for _ in 1..max {
        let Some(next) = response.next_page() else {
            return Ok((all, false));
        };
        response = transport.send(Request::get(next)).await?;
        all.extend(response.json::<Vec<T>>()?);
    }
    Ok((all, response.next_page().is_some()))
}

/// The review threads of the pull request; none without an account (GraphQL wants one).
async fn threads(connector: &GitHubConnector, repository: &str, number: u64) -> Result<Vec<ReviewThread>> {
    if !connector.signed_in {
        return Ok(Vec::new());
    }
    let (owner, name) = repository.split_once('/').ok_or(Error::NotFound)?;
    let mut threads = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..THREAD_PAGES {
        let request = Request::new(Method::Post, connector.graphql()).json(serde_json::json!({
            "query": THREADS,
            "variables": { "owner": owner, "name": name, "number": number, "after": after },
        }));
        let answer: Answer = connector.read.send(request).await?.json()?;
        if let Some(error) = answer.errors.first() {
            return Err(match error.kind.as_deref() {
                Some("NOT_FOUND") => Error::NotFound,
                Some("FORBIDDEN") => Error::Unauthorized(error.message.clone()),
                _ => Error::Other(format!("GitHub: {}", error.message)),
            });
        }
        let page = answer
            .data
            .and_then(|data| data.repository)
            .and_then(|repository| repository.pull_request)
            .ok_or(Error::NotFound)?
            .review_threads;
        threads.extend(page.nodes.into_iter().map(Thread::thread));
        // Said to go on without saying from where: page 1 would be read again.
        match page.page_info.end_cursor {
            Some(cursor) if page.page_info.has_next_page => after = Some(cursor),
            _ => break,
        }
    }
    Ok(threads)
}

#[derive(Debug, Deserialize)]
struct Pull {
    head: Sha,
    base: Sha,
    #[serde(default)]
    changed_files: u64,
}

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
}

/// A commit in a list (`/pulls/{n}/commits`).
#[derive(Debug, Deserialize)]
struct CommitEntry {
    sha: String,
    commit: CommitData,
    author: Option<crate::api::User>,
    #[serde(default, deserialize_with = "null_as_default")]
    parents: Vec<Sha>,
}

#[derive(Debug, Deserialize)]
struct CommitData {
    #[serde(default)]
    message: String,
    author: Option<GitAuthor>,
}

#[derive(Debug, Deserialize)]
struct GitAuthor {
    name: Option<String>,
    date: Option<String>,
}

impl CommitEntry {
    fn commit(self) -> ChangeCommit {
        let title = self.commit.message.lines().next().unwrap_or_default().to_owned();
        let git = self.commit.author;
        ChangeCommit {
            sha: self.sha,
            title,
            // The account the commit is linked to, else the name git has.
            author: self
                .author
                .map(|user| user.login)
                .or_else(|| git.as_ref().and_then(|git| git.name.clone())),
            at: git.and_then(|git| git.date).as_deref().and_then(Timestamp::parse),
        }
    }
}

/// A commit's or a comparison's files.
#[derive(Debug, Deserialize)]
struct Compared {
    #[serde(default, deserialize_with = "null_as_default")]
    files: Vec<File>,
}

#[derive(Debug, Deserialize)]
struct File {
    filename: String,
    previous_filename: Option<String>,
    status: String,
    #[serde(default)]
    additions: u32,
    #[serde(default)]
    deletions: u32,
    patch: Option<String>,
}

impl File {
    fn changed(self) -> ChangedFile {
        let status = match self.status.as_str() {
            "added" => FileStatus::Added,
            "copied" => FileStatus::Copied,
            "removed" => FileStatus::Removed,
            "renamed" => FileStatus::Renamed,
            _ => FileStatus::Modified,
        };
        ChangedFile {
            path: self.filename,
            old_path: self.previous_filename,
            status,
            added: self.additions,
            removed: self.deletions,
            patch: self.patch,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Answer {
    data: Option<Data>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Debug, Deserialize)]
struct GraphQlError {
    message: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Data {
    repository: Option<Repository>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    pull_request: Option<PullThreads>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullThreads {
    review_threads: ThreadPage,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadPage {
    page_info: PageInfo,
    nodes: Vec<Thread>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u32>,
    start_line: Option<u32>,
    diff_side: Option<String>,
    comments: ThreadComments,
}

#[derive(Debug, Deserialize)]
struct ThreadComments {
    nodes: Vec<ThreadComment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadComment {
    id: String,
    /// The number a link to it has (`#discussion_r…`); a string: it is over 32 bits.
    full_database_id: Option<String>,
    author: Option<Author>,
    #[serde(default)]
    body: String,
    created_at: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(rename = "__typename", default)]
    kind: String,
}

impl Thread {
    fn thread(self) -> ReviewThread {
        ReviewThread {
            id: self.id,
            path: self.path,
            side: if self.diff_side.as_deref() == Some("LEFT") {
                Side::Old
            } else {
                Side::New
            },
            line: self.line,
            start_line: self.start_line,
            outdated: self.is_outdated,
            resolved: self.is_resolved,
            comments: self
                .comments
                .nodes
                .into_iter()
                .map(|comment| Comment {
                    id: comment.full_database_id.unwrap_or(comment.id),
                    // A deleted account: GitHub's own name for it.
                    author: comment
                        .author
                        .as_ref()
                        .map_or_else(|| "ghost".to_owned(), |author| author.login.clone()),
                    author_is_bot: comment.author.as_ref().is_some_and(|author| author.kind == "Bot"),
                    avatar: comment.author.and_then(|author| author.avatar_url),
                    body: comment.body,
                    at: Timestamp::parse(&comment.created_at).unwrap_or(Timestamp(0)),
                    review: None,
                    on_code: true,
                })
                .collect(),
        }
    }
}
