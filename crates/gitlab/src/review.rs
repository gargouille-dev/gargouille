//! A merge request's changes for its review: its commits, the diffs of a range of them, and the
//! discussions on its lines.

use gargouille_model::{
    ChangeCommit, ChangeRange, ChangedFile, Changes, Comment, FileStatus, FilesLeftOut, LineComment, ReviewThread,
    Side, Timestamp, Verdict, bound_patches, count_lines, is_commit_id, line_in_patch,
};
use gargouille_source::http::{Method, Request, Response, Transport};
use gargouille_source::{Error, Receipt, Result};
use serde::Deserialize;

use crate::api::{Position, null_as_default};
use crate::project_id;

/// Pages of 100 diffs read at most: 1 000 files.
const FILE_PAGES: usize = 10;
/// Pages of 100 commits read at most.
const COMMIT_PAGES: usize = 3;
/// Pages of 100 discussions read at most.
const DISCUSSION_PAGES: usize = 10;

/// The changes of merge request `iid` of `project` over `range`.
pub(crate) async fn changes(
    transport: &dyn Transport,
    project: &str,
    iid: u64,
    range: &ChangeRange,
) -> Result<Changes> {
    if let ChangeRange::Commits { first, last } = range
        && !(is_commit_id(first) && is_commit_id(last))
    {
        return Err(Error::Other("not a commit id".to_owned()));
    }
    let project = format!("/projects/{}", project_id(project));
    let request = format!("{project}/merge_requests/{iid}");
    let hundred = |path: String| Request::get(path).query("per_page", "100");
    let (merge_request, (mut commits, _), (discussions, _)) = futures::try_join!(
        get::<MergeRequest>(transport, Request::get(request.clone())),
        pages::<CommitEntry>(transport, hundred(format!("{request}/commits")), COMMIT_PAGES),
        pages::<Discussion>(transport, hundred(format!("{request}/discussions")), DISCUSSION_PAGES),
    )?;
    // GitLab lists them newest first.
    commits.reverse();
    let refs = merge_request.diff_refs.unwrap_or_default();
    let (base, (diffs, more)) = match range {
        ChangeRange::All => (
            refs.base_sha.clone(),
            pages::<Diff>(transport, hundred(format!("{request}/diffs")), FILE_PAGES).await?,
        ),
        ChangeRange::Commits { first, last } => {
            let at = |sha: &str| commits.iter().position(|commit| commit.id == sha);
            let (Some(from), Some(to)) = (at(first), at(last)) else {
                return Err(Error::NotFound);
            };
            if from > to {
                return Err(Error::Other("the first commit comes after the last".to_owned()));
            }
            let commit: Commit = get(transport, Request::get(format!("{project}/repository/commits/{first}"))).await?;
            // Its parent, a commit id, or none: a root commit, reviewed alone.
            let parent = match commit.parent_ids.into_iter().next() {
                Some(parent) if is_commit_id(&parent) => Some(parent),
                Some(_) => return Err(Error::NotFound),
                None => None,
            };
            let diffs = if first == last {
                pages::<Diff>(
                    transport,
                    hundred(format!("{project}/repository/commits/{first}/diff")),
                    FILE_PAGES,
                )
                .await?
            } else {
                let parent = parent.clone().ok_or(Error::NotFound)?;
                let compared: Compared = get(
                    transport,
                    Request::get(format!("{project}/repository/compare"))
                        .query("from", parent)
                        .query("to", last.clone()),
                )
                .await?;
                // Cut short by GitLab's time limit: some files may be missing.
                (compared.diffs, compared.compare_timeout)
            };
            (parent.unwrap_or_default(), diffs)
        }
    };
    let read = diffs.len();
    let mut files: Vec<ChangedFile> = diffs.into_iter().map(Diff::changed).collect();
    bound_patches(&mut files);
    // "1000+" when GitLab stopped counting: no total then.
    // The merge request's count is all of its files: a range's own count is not known.
    let total = merge_request
        .changes_count
        .parse::<u32>()
        .ok()
        .filter(|_| *range == ChangeRange::All);
    let files_left_out = more.then(|| FilesLeftOut {
        total: total.filter(|&total| usize::try_from(total).is_ok_and(|total| total > read)),
    });
    let head = refs.head_sha;
    Ok(Changes {
        base,
        threads: discussions
            .into_iter()
            .filter_map(|discussion| discussion.thread(&head))
            .collect(),
        head,
        commits: commits.into_iter().map(CommitEntry::commit).collect(),
        files,
        files_left_out,
    })
}

/// Submits a review of merge request `request` (its API path) with the write token, in GitLab's
/// steps: the summary and each line comment a draft note (a line on its lines, an unchanged line
/// on both sides), then the approval, then the drafts published together. Nothing is public
/// before the last step: when one before it fails, the drafts made are taken back (a retry adds
/// nothing twice), and an approval already given is not asked again. Read first: the merge
/// request's diff refs (refused when its head is not `head`, or when a sha is missing), and its
/// diffs to place the lines; a line the diff does not show sends nothing. GitLab is not asked for
/// changes here: refused.
pub(crate) async fn submit(
    transport: &dyn Transport,
    request: &str,
    verdict: Verdict,
    body: &str,
    comments: &[LineComment],
    head: Option<&str>,
) -> Result<Receipt> {
    let said = !body.trim().is_empty();
    match verdict {
        Verdict::RequestChanges => return Err(Error::Unsupported),
        Verdict::Comment if !said && comments.is_empty() => {
            return Err(Error::Other("an empty review is not submitted".to_owned()));
        }
        _ => {}
    }
    if head.is_some_and(|head| !is_commit_id(head)) {
        return Err(Error::Other("a review is given on a commit".to_owned()));
    }
    let refs = if comments.is_empty() && head.is_none() {
        None
    } else {
        let merge_request: MergeRequest = get(transport, Request::get(request.to_owned())).await?;
        let refs = merge_request
            .diff_refs
            .ok_or_else(|| Error::Other("GitLab gave no diff refs".to_owned()))?;
        if head.is_some_and(|head| head != refs.head_sha) {
            return Err(Error::Other(
                "the merge request moved since it was read: read it again".to_owned(),
            ));
        }
        if !is_commit_id(&refs.head_sha) {
            return Err(Error::Other("GitLab gave no head commit: read it again".to_owned()));
        }
        Some(refs)
    };
    let mut notes = Vec::new();
    if said {
        notes.push(serde_json::json!({ "note": body }));
    }
    if let Some(refs) = refs.as_ref().filter(|_| !comments.is_empty()) {
        if !is_commit_id(&refs.base_sha) || !is_commit_id(&refs.start_sha) {
            return Err(Error::Other(
                "GitLab gave no base for the lines: read it again".to_owned(),
            ));
        }
        let (diffs, _) = pages::<Diff>(
            transport,
            Request::get(format!("{request}/diffs")).query("per_page", "100"),
            FILE_PAGES,
        )
        .await?;
        for comment in comments {
            notes.push(draft_note(refs, &diffs, comment)?);
        }
    }
    let mut drafts = Vec::new();
    let mut quota = None;
    let published = publish(
        transport,
        request,
        verdict,
        refs.as_ref(),
        notes,
        &mut drafts,
        &mut quota,
    )
    .await;
    if let Err(error) = published {
        // Taken back as far as GitLab lets: what is left stays a draft, the user's only.
        for id in drafts {
            let _ = transport
                .send(Request::new(Method::Delete, format!("{request}/draft_notes/{id}")))
                .await;
        }
        return Err(error);
    }
    Ok(Receipt {
        quota,
        ..Receipt::default()
    })
}

/// The steps of [`submit`] that write: `notes` as drafts (their ids kept in `drafts`), the
/// approval, the drafts published.
async fn publish(
    transport: &dyn Transport,
    request: &str,
    verdict: Verdict,
    refs: Option<&DiffRefs>,
    notes: Vec<serde_json::Value>,
    drafts: &mut Vec<u64>,
    quota: &mut Option<gargouille_source::Quota>,
) -> Result<()> {
    for note in notes {
        let response = transport
            .send(Request::new(Method::Post, format!("{request}/draft_notes")).json(note))
            .await?;
        *quota = response.quota().or(quota.take());
        drafts.push(response.json::<Created>()?.id);
    }
    if verdict == Verdict::Approve {
        let approvals: Approvals = get(transport, Request::get(format!("{request}/approvals"))).await?;
        if !approvals.user_has_approved {
            let mut approval = Request::new(Method::Post, format!("{request}/approve"));
            if let Some(refs) = refs {
                approval = approval.json(serde_json::json!({ "sha": refs.head_sha }));
            }
            let response = transport.send(approval).await?;
            *quota = response.quota().or(quota.take());
        }
    }
    if !drafts.is_empty() {
        let response = transport
            .send(Request::new(
                Method::Post,
                format!("{request}/draft_notes/bulk_publish"),
            ))
            .await?;
        *quota = response.quota().or(quota.take());
    }
    Ok(())
}

/// The draft note of `comment`, placed in `diffs` against `refs`: in the file at its path on its
/// side (not a file deleted for the new side, nor one added for the old), by its path after the
/// change first.
fn draft_note(refs: &DiffRefs, diffs: &[Diff], comment: &LineComment) -> Result<serde_json::Value> {
    let not_shown = || Error::Other(format!("{} line {} is not in the diff", comment.path, comment.line));
    let on_side = |diff: &&Diff| match comment.side {
        Side::New => !diff.deleted_file,
        Side::Old => !diff.new_file,
    };
    let diff = diffs
        .iter()
        .filter(on_side)
        .find(|diff| diff.new_path == comment.path)
        .or_else(|| {
            diffs
                .iter()
                .filter(on_side)
                .find(|diff| comment.side == Side::Old && diff.old_path == comment.path)
        })
        .ok_or_else(not_shown)?;
    let (old, new) = line_in_patch(&diff.diff, comment.side, comment.line).ok_or_else(not_shown)?;
    let mut position = serde_json::json!({
        "position_type": "text",
        "base_sha": refs.base_sha,
        "start_sha": refs.start_sha,
        "head_sha": refs.head_sha,
        "old_path": diff.old_path,
        "new_path": diff.new_path,
    });
    if let Some(old) = old {
        position["old_line"] = old.into();
    }
    if let Some(new) = new {
        position["new_line"] = new.into();
    }
    let note = match comment.start_line.filter(|&start| start < comment.line) {
        Some(start) => format!("Lines {start}–{}: {}", comment.line, comment.body),
        None => comment.body.clone(),
    };
    Ok(serde_json::json!({ "note": note, "position": position }))
}

/// A draft note GitLab made.
#[derive(Debug, Deserialize)]
struct Created {
    id: u64,
}

/// A merge request's approvals, as the write token's user sees them.
#[derive(Debug, Deserialize)]
struct Approvals {
    #[serde(default, deserialize_with = "null_as_default")]
    user_has_approved: bool,
}

async fn get<T: serde::de::DeserializeOwned>(transport: &dyn Transport, request: Request) -> Result<T> {
    transport.send(request).await?.json()
}

/// The entries of up to `max` pages of a list, and whether more pages follow.
pub(crate) async fn pages<T: serde::de::DeserializeOwned>(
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

#[derive(Debug, Deserialize)]
struct MergeRequest {
    diff_refs: Option<DiffRefs>,
    #[serde(default, deserialize_with = "null_as_default")]
    changes_count: String,
}

#[derive(Debug, Default, Deserialize)]
#[allow(clippy::struct_field_names, reason = "GitLab's names")]
struct DiffRefs {
    #[serde(default, deserialize_with = "null_as_default")]
    base_sha: String,
    #[serde(default, deserialize_with = "null_as_default")]
    start_sha: String,
    #[serde(default, deserialize_with = "null_as_default")]
    head_sha: String,
}

#[derive(Debug, Deserialize)]
struct CommitEntry {
    id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    title: String,
    author_name: Option<String>,
    authored_date: Option<String>,
    created_at: Option<String>,
}

impl CommitEntry {
    fn commit(self) -> ChangeCommit {
        ChangeCommit {
            sha: self.id,
            title: self.title,
            author: self.author_name,
            at: self
                .authored_date
                .or(self.created_at)
                .as_deref()
                .and_then(Timestamp::parse),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Commit {
    #[serde(default, deserialize_with = "null_as_default")]
    parent_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Compared {
    #[serde(default, deserialize_with = "null_as_default")]
    diffs: Vec<Diff>,
    /// GitLab stopped comparing: the diffs may be fewer than the change has.
    #[serde(default, deserialize_with = "null_as_default")]
    compare_timeout: bool,
}

#[derive(Debug, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    clippy::struct_field_names,
    reason = "a diff's fields, as GitLab names them"
)]
struct Diff {
    #[serde(default, deserialize_with = "null_as_default")]
    old_path: String,
    #[serde(default, deserialize_with = "null_as_default")]
    new_path: String,
    #[serde(default, deserialize_with = "null_as_default")]
    new_file: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    renamed_file: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    deleted_file: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    diff: String,
    #[serde(default)]
    too_large: Option<bool>,
}

impl Diff {
    fn changed(self) -> ChangedFile {
        let status = if self.new_file {
            FileStatus::Added
        } else if self.deleted_file {
            FileStatus::Removed
        } else if self.renamed_file {
            FileStatus::Renamed
        } else {
            FileStatus::Modified
        };
        let (added, removed) = count_lines(&self.diff);
        // Collapsed or too large: GitLab sends no diff; binary: a sentence, no hunk.
        let shown = self.diff.starts_with("@@") && self.too_large != Some(true);
        ChangedFile {
            path: if status == FileStatus::Removed {
                self.old_path.clone()
            } else {
                self.new_path
            },
            old_path: (status == FileStatus::Renamed).then_some(self.old_path),
            status,
            added,
            removed,
            patch: shown.then_some(self.diff),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Discussion {
    id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    notes: Vec<Note>,
}

#[derive(Debug, Deserialize)]
struct Note {
    id: u64,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    system: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    resolved: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    body: String,
    author: Option<Author>,
    created_at: Option<String>,
    position: Option<Position>,
}

#[derive(Debug, Deserialize)]
struct Author {
    username: String,
    #[serde(default, deserialize_with = "null_as_default")]
    bot: bool,
    #[serde(default)]
    avatar_url: Option<String>,
}

impl Discussion {
    /// The thread it is when it starts on a line of the diff; given on another head than
    /// `head`, outdated.
    fn thread(self, head: &str) -> Option<ReviewThread> {
        let first = self.notes.first()?;
        let position = first.position.as_ref()?;
        let (path, side, line) = position.line(first.kind.as_deref())?;
        let path = path.to_owned();
        let start_line = position
            .line_range
            .as_ref()
            .and_then(|range| range.start.as_ref())
            .and_then(|start| match side {
                Side::New => start.new_line,
                Side::Old => start.old_line,
            })
            .filter(|&start| start != line);
        let outdated = position.head_sha.as_deref().is_some_and(|sha| sha != head);
        let resolved = first.resolved;
        Some(ReviewThread {
            id: self.id,
            path,
            side,
            line: Some(line),
            start_line,
            outdated,
            resolved,
            comments: self
                .notes
                .into_iter()
                .filter(|note| !note.system)
                .map(|note| Comment {
                    id: note.id.to_string(),
                    author_is_bot: note.author.as_ref().is_some_and(|author| author.bot),
                    avatar: note.author.as_ref().and_then(|author| author.avatar_url.clone()),
                    author: note.author.map_or_else(String::new, |author| author.username),
                    body: note.body,
                    at: note
                        .created_at
                        .as_deref()
                        .and_then(Timestamp::parse)
                        .unwrap_or(Timestamp(0)),
                    review: None,
                    on_code: true,
                })
                .collect(),
        })
    }
}
