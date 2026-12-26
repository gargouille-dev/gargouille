//! Briefs (#41) of the open items of the inbox (an event feed's, #418) that need the user, in a task of their own woken after each
//! round of background details reads and when an item is opened (taken first); rounds asked for
//! while one runs make one more, not one each. Items of a connection not connected are left as they
//! are. Each brief: the rules first ([`gargouille_brief::rules`]), then, when `providers.toml` gives the
//! `brief` role a model, a call to it with a schema, then the guard; never over ACP. Without a
//! model only the rules run, and no text is written.
//!
//! An item is briefed again only when what its brief is asked from changes (its fingerprint: the
//! prompt, the model, the actions offered with what they carry, the prompt's version); a brief
//! asked from the same still holds for the
//! item's newer versions. An item's brief, the one shown, is its latest brief: an attempt that
//! wrote none (waiting for a call, no answer, an answer refused) is stored as where its next call
//! stands and never replaces it (#581); the brief stays, for the item's newer versions too, until
//! the next one is written. A round reads the inbox once and queues what is due (the newest
//! first), writing nothing while an item waits for its call: the inbox lists an item once its
//! brief placed it ([`Sorting`], #583). It then asks the
//! model about [`CONCURRENT_CALLS`] items at a time until the queue is empty or
//! [`MAX_CALLS_PER_DAY`] calls were sent in the last day; those left are then written as waiting
//! (their brief stays shown; one with none shows the rules', and is listed where they put it).
//! A brief written tells the user when it placed its item in Needs you. Each item is read again just before its call, so what changed since the round began is in
//! its prompt. An item opened while a round runs goes to the front of its queue; items that come
//! due while it runs (a feed read) join its end. A call that gave no answer is tried again later,
//! longer after each failure in a row ([`retry_after`]: 30 min, 2 h, then a day; the count is kept
//! with the brief, and starts again once the model answers or what is asked changes); an answer the
//! guard refused, only when the item changes; both at once, whatever the wait, when the user asks
//! ([`crate::Engine::retry_briefs`]). How far a round is, which briefs failed and whether
//! the day's calls are spent is in [`crate::Status::briefs`].
//!
//! A round that wrote a brief prunes the earlier ones the improvement loop's eval sets will not
//! need: a brief the user did something with (accepted, edited, corrected, rated) is kept, and so
//! are each item's [`KEPT_PER_ITEM`] latest; the others go with their `ignored` outcome.

use std::sync::Arc;
use std::time::Duration;

use gargouille_brief::{Facts, Found, Group, Outcome, PROMPT_VERSION, Rule, Suggested, Written};
use gargouille_llm::Role;
use gargouille_model::{Care, ItemKey, ItemState, Timestamp};
use gargouille_store::{BriefRow, NewBrief, WrittenRow};

use crate::providers::ModelsChanged;
use crate::{Result, Shared, agents, details, inbox, models, sync};

/// How many brief calls a round has running at once.
pub(crate) const CONCURRENT_CALLS: usize = 4;

/// The most brief calls sent in a day (the last 24 hours).
pub(crate) const MAX_CALLS_PER_DAY: u64 = 200;

/// How long an item's brief waits before it is asked again after `failures` calls in a row gave
/// no answer: 30 min after the first, 2 h after the second, a day after the third and those after.
pub(crate) fn retry_after(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::from_mins(30),
        2 => Duration::from_hours(2),
        _ => Duration::from_hours(24),
    }
}

/// Whether a brief whose `failures` calls in a row gave no answer, the last at `at`, is asked
/// again `now`. A clock gone back waits.
pub(crate) fn call_due(failures: u32, at: Timestamp, now: Timestamp) -> bool {
    let waited = now.0.saturating_sub(at.0);
    u128::try_from(waited).is_ok_and(|waited| waited >= retry_after(failures).as_millis())
}

/// How many calls in a row will have failed when one more does, `latest` the brief it replaces:
/// one more when it failed the same way asked from the same `fingerprint`, else the first.
pub(crate) fn failures_in_a_row(latest: Option<&BriefRow>, fingerprint: &str) -> u32 {
    match latest {
        Some(latest) if latest.fingerprint == fingerprint && latest.failure.as_deref() == Some("call") => {
            latest.call_failures.max(1).saturating_add(1)
        }
        _ => 1,
    }
}

/// How many of an item's latest briefs pruning keeps ([`gargouille_store::Writer::prune_briefs`]):
/// its brief and the two before it. Those the user did something with are kept whatever their age.
pub(crate) const KEPT_PER_ITEM: usize = 3;

/// The most of an item's text a prompt holds (12 KiB): enough for a brief, cheap to send.
const MAX_ITEM_BYTES: usize = 12 * 1024;

/// An item's brief, as the inbox and the item's page show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemBrief {
    /// Its id, for [`crate::Engine::record_outcome`].
    pub id: i64,
    /// What the rules found.
    pub rule: Option<Rule>,
    /// Where it puts the item: the model's say, or the rules'.
    pub group: Option<Group>,
    /// What it suggests, as the source offered it: the model's, or the rules'.
    pub actions: Vec<Suggested>,
    /// What the model wrote; none without a model (or when its answer was refused).
    pub written: Option<BriefText>,
    /// When it was written.
    pub at: Timestamp,
}

/// What the model wrote of an item, once guarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefText {
    /// One line.
    pub title: String,
    /// A sentence or two.
    pub body: String,
    /// Why it is here.
    pub why: String,
    /// The model that wrote it.
    pub model: String,
}

impl ItemBrief {
    /// The brief `row` stores; none when it says nothing (no rule held, no text).
    pub(crate) fn of(row: &BriefRow) -> Option<Self> {
        let rule = row.rule.as_deref().and_then(Rule::parse);
        let written = row.written.as_ref().map(|written| BriefText {
            title: written.title.clone(),
            body: written.body.clone(),
            why: written.why.clone(),
            model: written.model.clone(),
        });
        if rule.is_none() && written.is_none() {
            return None;
        }
        Some(Self {
            id: row.id,
            rule,
            group: row.group.as_deref().and_then(Group::parse),
            actions: serde_json::from_str(&row.actions).unwrap_or_default(),
            written,
            at: row.at,
        })
    }
}

/// Where the briefs a model writes stand, for the status bar: published by each round of briefs
/// as it goes ([`crate::Status::briefs`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BriefsStatus {
    /// The items whose brief the round running is still to write, in order, as far as the day's
    /// calls go.
    pub queued: Vec<ItemKey>,
    /// The items whose brief is being written.
    pub writing: Vec<ItemKey>,
    /// How many briefs the round running asked the model for so far, answered or not.
    pub written: usize,
    /// The open items that need the user whose brief the model did not write (no answer, or an
    /// answer refused), once no round runs: [`crate::Engine::retry_briefs`] asks again.
    pub failed: Vec<ItemKey>,
    /// The day's brief calls are spent (200 in the last 24 hours) and items wait for one, showing
    /// their brief meanwhile (the rules' when they have none).
    pub budget_spent: bool,
}

impl BriefsStatus {
    /// The briefs of the round running: written, being written and queued; 0 when none runs.
    #[must_use]
    pub fn total(&self) -> usize {
        self.written + self.writing.len() + self.queued.len()
    }

    /// Whether briefs are being written.
    #[must_use]
    pub fn running(&self) -> bool {
        !self.writing.is_empty() || !self.queued.is_empty()
    }

    /// The items whose brief the round running is to write: queued, then being written.
    pub fn being_briefed(&self) -> impl Iterator<Item = &ItemKey> {
        self.queued.iter().chain(&self.writing)
    }

    /// Whether item `key`'s brief is queued or being written by the round running.
    #[must_use]
    pub fn briefing(&self, key: &ItemKey) -> bool {
        self.being_briefed().any(|briefed| briefed == key)
    }
}

/// Item `key` was just opened (its details read): briefed next by the round running, or first by
/// the next round, which is woken; rounds asked for while one runs make one more round, not one
/// each.
pub(crate) fn opened(shared: &Shared, key: ItemKey) {
    *shared
        .briefs_first
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(key);
    shared.briefs_nudge.notify_one();
    shared.briefs_wake.notify_one();
}

/// The inbox may have new items to brief (a round of details ended): the round running looks.
pub(crate) fn inbox_changed(shared: &Shared) {
    shared.briefs_stale.store(true, std::sync::atomic::Ordering::SeqCst);
    shared.briefs_nudge.notify_one();
    shared.briefs_wake.notify_one();
}

/// The briefs that failed are written again, in a round of their own.
pub(crate) async fn retry(shared: &Shared) {
    let failed = shared.status.borrow().briefs.failed.clone();
    shared
        .briefs_retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(failed);
    round(shared).await;
}

/// Briefs in the background each time a round is asked for ([`opened`], a round of details).
pub(crate) async fn in_background(shared: std::sync::Arc<Shared>) {
    loop {
        shared.briefs_wake.notified().await;
        round(&shared).await;
    }
}

/// Follows `[models]` of `providers.toml`: each time it `changed`, the briefs are written again
/// with the model now chosen (or by the rules alone), and the frontends told
/// ([`crate::Changed::Models`]; nothing is recorded: it is a file).
pub(crate) async fn follow_models(
    shared: Arc<Shared>,
    mut changed: tokio::sync::mpsc::UnboundedReceiver<ModelsChanged>,
) {
    while let Some(told) = changed.recv().await {
        // A round of its own, whether the feeds are read in the background or not.
        let briefing = Arc::clone(&shared);
        tokio::spawn(async move { round(&briefing).await });
        shared.publish_unrecorded(crate::Changed::Models, String::new()).await;
        drop(told);
    }
}

/// Briefs the open items that need the user whose brief is due, then says which failed.
pub(crate) async fn round(shared: &Shared) {
    let _round = shared.briefs_round.lock().await;
    let (wrote, day_left) = match write_due(shared).await {
        Ok(done) => done,
        Err(error) => {
            tracing::warn!("cannot brief the items that need the user: {error}");
            (false, None)
        }
    };
    let (failed, waiting) = settled(shared).await.unwrap_or_else(|error| {
        tracing::warn!("cannot tell which briefs failed: {error}");
        (Vec::new(), false)
    });
    shared.status.send_modify(|status| {
        status.briefs = BriefsStatus {
            failed,
            budget_spent: waiting && day_left == Some(0),
            ..BriefsStatus::default()
        };
    });
    // Only a new brief makes one more to prune; nothing the user sees changes.
    if wrote {
        match shared
            .store(|store| store.write(|w| w.prune_briefs(KEPT_PER_ITEM)))
            .await
        {
            Ok((removed, _)) if removed > 0 => tracing::debug!("briefs: pruned {removed} earlier ones"),
            Ok(_) => {}
            Err(error) => tracing::warn!("cannot prune the earlier briefs: {error}"),
        }
    }
}

/// The open items of the inbox that need the user, the newest first.
async fn open_needing(shared: &Shared) -> Result<(Vec<inbox::InboxRow>, inbox::Known)> {
    let (entries, known) = inbox::event_entries(shared).await?;
    let mut open: Vec<inbox::InboxRow> = inbox::merge(entries, &known)
        .into_iter()
        .filter(needs_a_brief)
        .collect();
    open.sort_by_key(|row| std::cmp::Reverse(row.item.updated_at));
    Ok((open, known))
}

/// Where the inbox's items stand with their briefs (#583): with briefs on, an item briefs are
/// written for is listed once its brief places it; one they can't be written for (briefs off, not
/// connected, not open, not the user's to do, moved by hand) is placed by the rules at once.
pub(crate) struct Sorting {
    /// A model briefs the items.
    on: bool,
    /// The connections connected: an item of another is not briefed.
    connected: std::collections::HashSet<String>,
}

impl Sorting {
    /// Whether briefs are on (a configuration that cannot be read is off, as the briefs
    /// themselves fall back to the rules), and which connections are connected, as of now.
    pub(crate) async fn read(shared: &Shared) -> Self {
        let on = models::model(shared, Role::Brief)
            .await
            .is_ok_and(|choice| choice.is_some());
        let connected = shared
            .connectors
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        Self { on, connected }
    }

    /// Whether `row`'s brief places it: briefs are on and one is written for it.
    fn briefed(&self, row: &inbox::InboxRow) -> bool {
        self.on && !row.moved && needs_a_brief(row) && self.connected.contains(&row.item.connection)
    }

    /// Whether the inbox holds `row` back while the agent sorts it: its brief places it, and
    /// nothing was tried for it yet ([`inbox::Known::briefs`]: a brief, or an attempt that failed
    /// or waits for tomorrow's calls, places it, by the rules for an attempt). Once listed, it is
    /// never held back again: a newer brief moves it.
    pub(crate) fn holds_back(&self, row: &inbox::InboxRow, known: &inbox::Known) -> bool {
        self.briefed(row) && !known.briefs.contains_key(&row.item.key)
    }

    /// Whether `row` was placed as it is now: by the rules, or by a brief (or an attempt) of its
    /// latest version. A notification waits for it.
    pub(crate) fn placed(&self, row: &inbox::InboxRow, known: &inbox::Known) -> bool {
        !self.briefed(row)
            || known
                .briefs
                .get(&row.item.key)
                .is_some_and(|latest| latest.version >= row.item.updated_at)
    }

    /// Whether a model briefs the items: the inbox is sorted by the agent.
    pub(crate) fn on(&self) -> bool {
        self.on
    }

    /// Whether `row` is in the inbox's Needs you: it needs the user, not done, and its brief
    /// does not put it elsewhere ([`agent_group`]).
    pub(crate) fn needs_you(&self, row: &inbox::InboxRow) -> bool {
        let group = row.brief.as_ref().and_then(|brief| brief.group);
        !row.done
            && row.care == Care::NeedsMe
            && agent_group(row.care, row.moved, group, self.on).is_none_or(|group| group == Group::NeedsYou)
    }
}

/// Where the agent puts an item, sorted by the agent (`agent`: a model briefs the items): an item
/// that needs the user (`care`) goes where its brief says (`brief`), unless the user moved it by
/// hand (`moved`). None when it is not the agent's to place: the rules' care says where it goes.
/// The one rule the inbox's groups and its notifications follow.
#[must_use]
pub fn agent_group(care: Care, moved: bool, brief: Option<Group>, agent: bool) -> Option<Group> {
    (agent && care == Care::NeedsMe && !moved).then_some(brief).flatten()
}

/// Whether `row` is briefed: it may still be open ([`ItemState::may_be_open`], as the rules
/// count it), not done, it needs the user. An item whose state is not known yet (listed by a
/// notification before its own read) waits for its brief like any other, rather than being
/// listed by the rules, then held back once read open (#798).
fn needs_a_brief(row: &inbox::InboxRow) -> bool {
    row.care == Care::NeedsMe && !row.done && row.item.state.may_be_open()
}

/// The open items that need the user whose latest brief the model failed to write, and whether
/// some wait for the day's calls.
async fn settled(shared: &Shared) -> Result<(Vec<ItemKey>, bool)> {
    let (open, known) = open_needing(shared).await?;
    let failure = |row: &inbox::InboxRow| known.briefs.get(&row.item.key).and_then(|brief| brief.failure.clone());
    let waiting = open.iter().any(|row| failure(row).as_deref() == Some("budget"));
    let failed = open
        .iter()
        .filter(|row| matches!(failure(row).as_deref(), Some("call" | "guard")))
        .map(|row| row.item.key.clone())
        .collect();
    Ok((failed, waiting))
}

/// An item's brief to write.
struct Due {
    /// Its rules' brief, which the model's replaces.
    brief: NewBrief,
    prompt: gargouille_llm::Prompt,
    offered: Vec<gargouille_brief::Offered>,
}

/// How a round asks: the model (none: the rules alone), and the items the user asked again.
struct Asking<'a> {
    choice: Option<&'a gargouille_llm::ModelChoice>,
    retrying: &'a std::collections::HashSet<ItemKey>,
}

/// `row`'s brief when it is due, built from its details as stored now; `latest` is its latest
/// brief, `can_call` whether a call is left. A brief that holds is kept for the item's version.
async fn prepare(
    shared: &Shared,
    row: &inbox::InboxRow,
    latest: Option<&BriefRow>,
    asking: &Asking<'_>,
    can_call: bool,
) -> Result<Option<Due>> {
    let item = &row.item;
    let lookup = item.key.clone();
    let details = shared.store(move |store| store.read(|r| r.details(&lookup))).await?;
    let sections = details.map(|details| details.sections);
    // Not connected (yet): nothing it offers is known, its brief stays as it is.
    let Ok(connector) = shared.connector(&item.connection) else {
        return Ok(None);
    };
    // Listed before its own read while its feed reads it: briefed from what its notification says,
    // it would be briefed again once read (#798). It waits for the read; one whose state stays
    // unknown once the read ended is briefed as it is.
    if being_read(shared, row) {
        return Ok(None);
    }
    // Details read in the background come first: a brief written without them would be written
    // again once they are. Not when they won't come (refused, failed, the quota kept for the
    // user): briefed from its row, the item is placed, not held back for good (#583).
    if sections.is_none()
        && details::in_background(connector.as_ref(), row)
        && details::coming(shared, item, std::time::Instant::now())
    {
        return Ok(None);
    }
    let actions = connector.actions(item, sections.as_deref().unwrap_or_default());
    let found = gargouille_brief::rules(&Facts {
        item,
        reason: row.reason,
        by_me: row.by_me,
        sections: sections.as_deref().unwrap_or_default(),
        actions: &actions,
    });
    let reference = gargouille_source::reference(&shared.kinds, &item.key);
    let text = agents::context::render(&reference, item, sections.as_deref(), MAX_ITEM_BYTES).unwrap_or_default();
    let offered = gargouille_brief::offered(&actions, sections.as_deref().unwrap_or_default());
    let prompt = gargouille_brief::prompt(&reference, &text, found.as_ref(), &offered);
    let model_name = asking.choice.map_or("rules", |choice| choice.model.as_str());
    let fingerprint = gargouille_brief::fingerprint(&prompt, model_name, &offered);
    if let Some(latest) = latest.filter(|latest| latest.fingerprint == fingerprint) {
        let retry = match latest.failure.as_deref() {
            // Asked again by the user.
            Some("call" | "guard") if asking.retrying.contains(&item.key) => can_call,
            // Longer after each failure in a row; no call left: it would only be written again as
            // waiting.
            Some("call") => can_call && call_due(latest.call_failures, latest.at, Timestamp::now()),
            Some("budget") => can_call,
            _ => false,
        };
        if !retry {
            if latest.version < item.updated_at {
                let (id, version) = (latest.id, item.updated_at);
                let ((), commit) = shared
                    .store(move |store| store.write(|w| w.brief_holds(id, version)))
                    .await?;
                shared.publish(commit);
            }
            return Ok(None);
        }
    }
    Ok(Some(Due {
        brief: rules_brief(item, fingerprint, found.as_ref()),
        prompt,
        offered,
    }))
}

/// Whether `row` is listed as a feed says before its own read (its state not known yet) while a
/// feed of it is still reading.
fn being_read(shared: &Shared, row: &inbox::InboxRow) -> bool {
    if row.item.state != ItemState::Unknown {
        return false;
    }
    let status = shared.status.borrow();
    row.feeds
        .iter()
        .any(|feed| status.feeds.get(feed).is_some_and(|feed| feed.syncing))
}

/// Writes `briefs` in one transaction and tells.
async fn put(shared: &Shared, briefs: Vec<NewBrief>) -> Result<()> {
    if briefs.is_empty() {
        return Ok(());
    }
    let ((), commit) = shared
        .store(move |store| {
            store.write(|w| {
                for brief in &briefs {
                    w.put_brief(brief)?;
                }
                Ok(())
            })
        })
        .await?;
    shared.publish(commit);
    Ok(())
}

/// The open items that need the user whose brief is due and asks the model, newest first, but
/// those in `known` (queued, written or being written). Without a model, the rules' brief of each
/// is written at once, in one transaction. With one, nothing is written while an item waits for
/// its call: an item with a brief keeps it until the next one replaces it (#581), one with none
/// is not listed until its brief places it (#583); when the day has no call left, each is written
/// as waiting (`budget`), the rules placing an item with no brief. One asked from the same (a
/// call that failed, asked again) is left as it is. A brief that still holds is kept for the
/// item's version ([`prepare`]); what this placed is told ([`sync::notify_new`]).
async fn scan(
    shared: &Shared,
    asking: &Asking<'_>,
    can_call: bool,
    known: &std::collections::HashSet<ItemKey>,
) -> Result<(Vec<inbox::InboxRow>, bool)> {
    let (open, stored) = open_needing(shared).await?;
    let (mut due, mut writes) = (Vec::new(), Vec::new());
    for row in open.into_iter().filter(|row| !known.contains(&row.item.key)) {
        let latest = stored.briefs.get(&row.item.key);
        let Some(Due { mut brief, .. }) = prepare(shared, &row, latest, asking, can_call).await? else {
            continue;
        };
        if asking.choice.is_some() {
            // Asked today: nothing is written while it waits for its call. An item with a brief
            // keeps it until the next one replaces it (#581); one with none is not listed until
            // its brief places it (#583). Not reached today, it is written as waiting once the
            // round's calls are spent.
            if can_call {
                due.push(row);
                continue;
            }
            // No call left today: written as waiting, the rules' brief placing an item with none.
            brief.failure = Some("budget".to_owned());
        }
        writes.push(brief);
    }
    let wrote = !writes.is_empty();
    put(shared, writes).await?;
    // A brief that holds for the item's new version, or one written as waiting (the rules placing
    // it), places it as it is now: told now. Without a model, the rules placed every item when
    // its feed stored it: told then.
    if asking.choice.is_some() {
        sync::notify_new(shared).await;
    }
    Ok((due, wrote))
}

/// The item asked first, when the round has it to brief: to the front of `queue`, or from the
/// store when it was not due when the round looked.
async fn ask_first(
    shared: &Shared,
    queue: &mut std::collections::VecDeque<inbox::InboxRow>,
    seen: &std::collections::HashSet<ItemKey>,
) -> Result<()> {
    let first = shared
        .briefs_first
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(first) = first else { return Ok(()) };
    if let Some(at) = queue.iter().position(|row| row.item.key == first) {
        if let Some(row) = queue.remove(at) {
            queue.push_front(row);
        }
    } else if !seen.contains(&first)
        && let Some(view) = crate::round::item(shared, first).await?
        && needs_a_brief(&view.row)
    {
        queue.push_front(view.row);
    }
    Ok(())
}

/// Briefs what is due: one queue, [`CONCURRENT_CALLS`] calls at a time, as far as the day's calls
/// go. Says whether it wrote a brief, and how many calls the day has left (none without a model).
async fn write_due(shared: &Shared) -> Result<(bool, Option<usize>)> {
    use futures::StreamExt as _;
    use std::collections::{HashSet, VecDeque};

    // What a feed read before this round is in its scan.
    shared.briefs_stale.store(false, std::sync::atomic::Ordering::SeqCst);
    let retrying = std::mem::take(
        &mut *shared
            .briefs_retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    // A configuration that cannot be read is no model: the rules still run.
    let choice = models::model(shared, Role::Brief).await.unwrap_or_else(|error| {
        tracing::warn!("briefs: rules only, {error}");
        None
    });
    let asking = Asking {
        choice: choice.as_ref(),
        retrying: &retrying,
    };
    let mut day_left = match &choice {
        Some(_) => {
            let day_ago = Timestamp(Timestamp::now().0 - 24 * 3600 * 1000);
            let sent = shared
                .store(move |store| store.read(|r| r.llm_calls_since(Role::Brief.as_str(), day_ago)))
                .await?;
            usize::try_from(MAX_CALLS_PER_DAY.saturating_sub(sent)).unwrap_or(usize::MAX)
        }
        None => 0,
    };
    // Items queued, written or being written by this round: each once.
    let mut seen = HashSet::new();
    let (due, mut wrote) = scan(shared, &asking, day_left > 0, &seen).await?;
    let Some(choice) = asking.choice else {
        return Ok((wrote, None));
    };
    seen.extend(due.iter().map(|row| row.item.key.clone()));
    let mut queue: VecDeque<inbox::InboxRow> = due.into();
    let mut calls = futures::stream::FuturesUnordered::new();
    let mut writing: Vec<ItemKey> = Vec::new();
    let mut written = 0;
    loop {
        if shared.briefs_stale.swap(false, std::sync::atomic::Ordering::SeqCst) {
            let (more, also) = scan(shared, &asking, day_left > 0, &seen).await?;
            wrote |= also;
            seen.extend(more.iter().map(|row| row.item.key.clone()));
            queue.extend(more);
        }
        ask_first(shared, &mut queue, &seen).await?;
        while calls.len() < CONCURRENT_CALLS && day_left > 0 {
            let Some(row) = queue.pop_front() else { break };
            seen.insert(row.item.key.clone());
            // Read again: what changed since the round began is in the prompt.
            let lookup = row.item.key.clone();
            let latest = shared.store(move |store| store.read(|r| r.brief(&lookup))).await?;
            let Some(due) = prepare(shared, &row, latest.as_ref(), &asking, true).await? else {
                continue;
            };
            day_left -= 1;
            writing.push(row.item.key.clone());
            let in_a_row = failures_in_a_row(latest.as_ref(), &due.brief.fingerprint);
            calls.push(call(shared, due, choice, in_a_row, (queue.len(), writing.len())));
        }
        let queued = queue.iter().take(day_left).map(|row| row.item.key.clone()).collect();
        let now = (writing.clone(), written);
        shared.status.send_modify(|status| {
            status.briefs.queued = queued;
            (status.briefs.writing, status.briefs.written) = now;
        });
        if calls.is_empty() {
            break;
        }
        tokio::select! {
            Some(brief) = calls.next() => {
                writing.retain(|key| key != &brief.item);
                written += 1;
                put(shared, vec![brief]).await?;
                // Placed by the agent: told when in Needs you.
                sync::notify_new(shared).await;
                wrote = true;
            }
            // An item opened, or new ones due: looked at above.
            () = shared.briefs_nudge.notified() => {}
        }
    }
    wrote |= wait_for_tomorrow(shared, queue, &asking).await?;
    // What the round placed and was not told yet (written as waiting, a brief held for a newer
    // version): told once.
    sync::notify_new(shared).await;
    Ok((wrote, Some(day_left)))
}

/// Asks the model for `due`'s brief, `in_a_row` calls for it having failed before; in a
/// `brief.call` span (at `debug`) with how deep the round's queue was (`depth`: queued, being
/// written), why it failed, and how long it took as it closes.
async fn call(
    shared: &Shared,
    due: Due,
    choice: &gargouille_llm::ModelChoice,
    in_a_row: u32,
    depth: (usize, usize),
) -> NewBrief {
    use tracing::Instrument as _;

    let Due {
        mut brief,
        prompt,
        offered,
    } = due;
    let span = tracing::debug_span!(
        "brief.call",
        item = %brief.item,
        queued = depth.0,
        writing = depth.1,
        failure = tracing::field::Empty,
    );
    async move {
        ask(shared, &mut brief, prompt, &offered, choice).await;
        if let Some(failure) = brief.failure.as_deref() {
            tracing::Span::current().record("failure", failure);
        }
        if brief.failure.as_deref() == Some("call") {
            brief.call_failures = in_a_row;
        }
        brief
    }
    .instrument(span)
    .await
}

/// No call left today: the items still in `queue` are written as waiting, in one transaction;
/// their brief stays shown, the rules placing one with none. Says whether it wrote any.
async fn wait_for_tomorrow(
    shared: &Shared,
    queue: std::collections::VecDeque<inbox::InboxRow>,
    asking: &Asking<'_>,
) -> Result<bool> {
    let mut left = Vec::new();
    for row in queue {
        let lookup = row.item.key.clone();
        let latest = shared.store(move |store| store.read(|r| r.brief(&lookup))).await?;
        if let Some(Due { mut brief, .. }) = prepare(shared, &row, latest.as_ref(), asking, false).await? {
            brief.failure = Some("budget".to_owned());
            left.push(brief);
        }
    }
    let wrote = !left.is_empty();
    put(shared, left).await?;
    Ok(wrote)
}

/// Asks `choice` (the `brief` role's model) `prompt`, `offered` actions to suggest: `brief` takes
/// what it wrote once guarded, or says why it did not.
async fn ask(
    shared: &Shared,
    brief: &mut NewBrief,
    prompt: gargouille_llm::Prompt,
    offered: &[gargouille_brief::Offered],
    choice: &gargouille_llm::ModelChoice,
) {
    let schema = gargouille_brief::schema(offered);
    let answer = models::call(shared, Role::Brief, choice, prompt, schema.clone()).await;
    brief.call = answer.call;
    match answer.result {
        Ok(value) => match gargouille_brief::guard(&value, &schema, offered) {
            Ok(written) => with_text(brief, written, &choice.provider, &choice.model),
            Err(rejected) => {
                brief.failure = Some("guard".to_owned());
                brief.rejected = Some(rejected.to_string());
            }
        },
        Err(error) => {
            tracing::info!("an item's brief gave no answer: {error}");
            brief.failure = Some("call".to_owned());
            brief.rejected = Some(error.to_string());
        }
    }
}

/// The brief of the rules alone: their finding, its group and actions.
fn rules_brief(item: &gargouille_model::Item, fingerprint: String, found: Option<&Found>) -> NewBrief {
    NewBrief {
        item: item.key.clone(),
        version: item.updated_at,
        fingerprint,
        rule: found.map(|found| found.rule.as_str().to_owned()),
        group: found.map(|found| found.group.as_str().to_owned()),
        actions: serde_json::to_string(&found.map_or_else(Vec::new, |found| found.actions.clone()))
            .unwrap_or_else(|_| "[]".to_owned()),
        written: None,
        call: None,
        failure: None,
        rejected: None,
        call_failures: 0,
        at: Timestamp::now(),
    }
}

/// `brief` with what model `model` of `provider` wrote: its text, its group and its actions.
fn with_text(brief: &mut NewBrief, written: Written, provider: &str, model: &str) {
    brief.group = Some(written.group.as_str().to_owned());
    brief.actions = serde_json::to_string(&written.actions).unwrap_or_else(|_| "[]".to_owned());
    brief.written = Some(WrittenRow {
        title: written.title,
        body: written.body,
        why: written.why,
        prompt_version: PROMPT_VERSION.to_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
    });
}

/// Keeps what the user said was wrong as the detail of the 👎 `outcome`.
pub(crate) async fn explain_down(shared: &Shared, outcome: i64, what: String) -> Result<()> {
    let ((), commit) = shared
        .store(move |store| store.write(|w| w.explain_down(outcome, &what)))
        .await?;
    shared.publish(commit);
    Ok(())
}

/// Records what the user did with brief `brief`; returns the outcome's id.
pub(crate) async fn record_outcome(shared: &Shared, brief: i64, outcome: Outcome) -> Result<i64> {
    let (id, commit) = shared
        .store(move |store| {
            store.write(|w| w.record_outcome(brief, outcome.kind(), outcome.detail(), Timestamp::now()))
        })
        .await?;
    shared.publish(commit);
    Ok(id)
}
