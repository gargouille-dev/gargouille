//! Code review: a pull or merge request's changes, read from its source when the review asks;
//! the line comments the user is writing and the files they marked viewed, kept in the store.

use std::sync::Arc;

use gargouille_model::{Action, ChangeRange, Changes, ItemKey, NewReviewDraft, Timestamp, Verdict};
use gargouille_source::Receipt;
use gargouille_store::Origin;

use crate::{Error, Result, Shared};

/// `key`'s changes over `range`, through the connection that read it. The pictures of the
/// people in its threads are read in the background ([`Changed::Avatars`](crate::Changed::Avatars)
/// says when they are there).
pub(crate) async fn changes(shared: &Arc<Shared>, key: ItemKey, range: ChangeRange) -> Result<Changes> {
    let lookup = key.clone();
    let item = shared
        .store(move |store| store.read(|r| r.item(&lookup)))
        .await?
        .ok_or_else(|| Error::UnknownItem(key.clone()))?;
    crate::ready(shared).await?;
    let connector = shared.connector(&item.connection)?;
    let changes = connector.changes(&key, &range).await?;
    let urls = crate::avatars::of_threads(&changes.threads);
    if !urls.is_empty() {
        let shared = Arc::clone(shared);
        tokio::spawn(async move { crate::avatars::read(&shared, &item.connection, &key, urls).await });
    }
    Ok(changes)
}

/// Submits the review of `key`: `verdict`, `body`, and its drafts as line comments, given on
/// `head` when said; the drafts submitted are forgotten once the source took them (those written
/// or changed meanwhile stay), kept when it did not.
pub(crate) async fn submit(
    shared: Arc<Shared>,
    key: ItemKey,
    verdict: Verdict,
    body: String,
    head: Option<String>,
) -> Result<Receipt> {
    let lookup = key.clone();
    let drafts = shared
        .store(move |store| store.read(|r| r.review_drafts(&lookup)))
        .await?;
    let action = Action::Review {
        verdict,
        body,
        comments: drafts.iter().map(gargouille_model::ReviewDraft::line_comment).collect(),
        head,
    };
    let receipt = crate::writes::perform(Arc::clone(&shared), key, action, Origin::Click, None).await?;
    // Those changed while the review was sent stay: what the source took is not what they say.
    if !drafts.is_empty() {
        shared
            .write(move |w| {
                for draft in &drafts {
                    w.delete_review_draft_as_read(draft)?;
                }
                Ok(())
            })
            .await?;
    }
    Ok(receipt)
}

/// Keeps `draft`; refused without text.
pub(crate) async fn add_draft(shared: &Arc<Shared>, draft: NewReviewDraft) -> Result<i64> {
    if draft.body.trim().is_empty() {
        return Err(Error::EmptyDraft);
    }
    shared
        .write(move |w| w.add_review_draft(&draft, Timestamp::now()))
        .await
}

/// Changes draft `id`'s text; refused without text.
pub(crate) async fn edit_draft(shared: &Arc<Shared>, id: i64, body: String) -> Result<bool> {
    if body.trim().is_empty() {
        return Err(Error::EmptyDraft);
    }
    shared
        .write(move |w| w.edit_review_draft(id, &body, Timestamp::now()))
        .await
}
