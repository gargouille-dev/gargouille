//! A session's branch pushed on the user's click, and a pull or merge request opened from it, each
//! logged like every write, the one opened linked to the session.

use std::sync::Arc;

use gargouille_model::Timestamp;
use gargouille_model::agent::{LinkFound, LinkState, OpenChange, PushOptions, Pushed, SessionKey};
use gargouille_source::{ChangeRequest, TokenUse};
use gargouille_store::Origin;

use super::required;
use crate::git::{Forge, forge, repo, snapshot};
use crate::{Engine, Error, Handle, Result, Shared};

/// Pushes session `key`'s worktree to `options.branch` with the connection's write token, then
/// opens a pull or merge request when asked, each logged; the one opened linked to the session.
async fn push(shared: Arc<Shared>, key: SessionKey, options: PushOptions) -> Result<Pushed> {
    let lock = shared.workspaces.lock(key);
    let _held = lock.lock().await;
    let worktree = required(&shared, key).await?;
    let git = &shared.git.git;
    let branch = options.branch;
    if !repo::valid_branch(git, &worktree.path, &branch).await? {
        return Err(Error::Git(format!("{branch:?} is not a branch name")));
    }
    crate::ready(&shared).await?;
    let forge = forge(&shared, &worktree.connection, &worktree.repository, TokenUse::Write)?;
    let connector = shared.connector(&worktree.connection)?;
    let id = logged(
        &shared,
        &forge,
        &worktree.connection,
        "push",
        serde_json::json!({ "branch": branch }),
        None,
    )
    .await?;
    // The commit pushed, by its id: a commit made while it is pushed is not marked pushed.
    let outcome = match repo::head(git, &worktree.path).await {
        Ok(commit) => repo::push(
            git,
            &worktree.path,
            &commit,
            &forge.url,
            &branch,
            forge.credentials.as_ref(),
        )
        .await
        .map(|()| commit),
        Err(error) => Err(error),
    };
    finished(&shared, id, outcome.as_ref().err().map(ToString::to_string), None).await?;
    let commit = outcome?;
    // What was pushed is saved: deleting the session does not warn about it.
    if let Err(error) = snapshot::mark_pushed(git, &worktree.path, key, &commit).await {
        tracing::warn!(%key, "cannot mark what was pushed: {error}");
    }
    let mut pushed = Pushed {
        branch: branch.clone(),
        change: None,
        url: None,
    };
    let Some(OpenChange { title, body, base }) = options.open_change else {
        return Ok(pushed);
    };
    let request = ChangeRequest {
        head: branch,
        base,
        title,
        body,
    };
    let opening = logged(
        &shared,
        &forge,
        &worktree.connection,
        "open_change",
        serde_json::json!({ "head": request.head, "base": request.base, "title": request.title, "body": request.body }),
        Some(id),
    )
    .await?;
    let outcome = connector.open_change(&worktree.repository, &request).await;
    let error = outcome.as_ref().err().map(ToString::to_string);
    let link = outcome.as_ref().ok().map(|item| item.url.clone());
    finished(&shared, opening, error, link).await?;
    let item = outcome?;
    // The user asked for it from this session: theirs, linked.
    let (linked, now) = (item.key.clone(), Timestamp::now());
    shared
        .write(move |w| w.set_link(key, &linked, LinkState::Linked, LinkFound::Opened, now))
        .await?;
    pushed.change = Some(item.key);
    pushed.url = Some(item.url);
    Ok(pushed)
}

/// Logs a write about `forge`'s repository, before it is sent: its id.
async fn logged(
    shared: &Shared,
    forge: &Forge,
    connection: &str,
    action: &'static str,
    payload: serde_json::Value,
    parent: Option<i64>,
) -> Result<i64> {
    let (about, connection) = (forge.logged_as.clone(), connection.to_owned());
    let origin = if parent.is_some() {
        Origin::FollowUp
    } else {
        Origin::Click
    };
    shared
        .write(move |w| {
            w.start_write_about(
                &about,
                &connection,
                action,
                Some(&payload),
                origin,
                parent,
                Timestamp::now(),
            )
        })
        .await
}

/// Logs how write `id` ended.
async fn finished(shared: &Shared, id: i64, error: Option<String>, link: Option<String>) -> Result<()> {
    shared
        .write(move |w| w.finish_write(id, error.as_deref(), link.as_deref()))
        .await
}

impl Engine {
    /// On the user's click: pushes `session`'s worktree (its `HEAD`) to `options.branch` at the
    /// source, with the connection's write token in git's environment only (never forced, no
    /// hook run), then opens a pull or merge request from it when asked, through the source.
    /// Both are logged like every write; the one opened is linked to the session.
    pub fn push(&self, session: SessionKey, options: PushOptions) -> Handle<Pushed> {
        self.spawn(move |shared| Box::pin(push(shared, session, options)))
    }
}
