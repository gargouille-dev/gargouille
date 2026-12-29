//! Open items that need the user have their details read in the background (#298): on each sync
//! round when they changed, never on a timer (#797), never at the cost of the quota.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use gargouille_model::{Care, Fact, ItemState, Reason, Review, ReviewState, Section, Timestamp};
use gargouille_source::{Error as SourceError, Fetched, Quota};

use super::{Script, TempDir, changes_from_now, entry, key, poll, start_idle};
use crate::{Changed, CommentFold, Engine, InboxQuery, Origin, Why};

/// An engine whose source has what needs the user read in the background.
fn engine(dir: &TempDir) -> (Arc<Script>, Engine) {
    let script = Arc::new(Script::default());
    *script.in_background.lock().unwrap() = true;
    let engine = start_idle(dir, &script);
    (script, engine)
}

/// The numbers of the items whose details were read since the last call.
fn read(script: &Script) -> Vec<u64> {
    script
        .details_read
        .lock()
        .unwrap()
        .drain(..)
        .map(|(key, _)| match key.item() {
            gargouille_model::ItemRef::Change(number) => *number,
            other => panic!("not a change: {other:?}"),
        })
        .collect()
}

/// A background round of details reads, at `at` on a clock that does not move by itself.
fn round(engine: &Engine, at: Instant) {
    block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            crate::details::round(&shared, at).await;
            Ok(())
        })
    }))
    .unwrap();
}

fn sync(engine: &Engine) {
    block_on(engine.sync_once()).unwrap();
}

fn facts(value: &str) -> Vec<Section> {
    vec![Section::Facts(vec![Fact {
        label: "checks".into(),
        value: value.into(),
        branch: None,
    }])]
}

fn stored(engine: &Engine, number: u64) -> Option<Vec<Section>> {
    block_on(engine.item(key(number))).unwrap().unwrap().sections
}

#[test]
fn open_items_that_need_me_are_read_on_each_round_they_changed_and_no_others() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    let mut draft = entry(3, Reason::Mention, Timestamp(100));
    draft.item.state = ItemState::Draft;
    let mut closed = entry(5, Reason::ReviewRequested, Timestamp(100));
    closed.item.state = ItemState::Closed;
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::Subscribed, Timestamp(100)),
            draft,
            entry(4, Reason::Author, Timestamp(100)),
            closed,
        ],
        "e1",
    )));
    let mut changes = engine.changes();

    sync(&engine);

    let mut first = read(&script);
    first.sort_unstable();
    assert_eq!(first, [1, 3], "the open items that need me, a draft too");
    assert!(stored(&engine, 1).is_some(), "stored");
    let published = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .any(|change| change.entity == crate::Changed::Details);
    assert!(published, "and published, so an open tab updates");

    // The user says a closed item needs them: still closed, nothing to read.
    block_on(engine.set_care(key(5), Some(Care::NeedsMe))).unwrap();
    sync(&engine);
    assert_eq!(read(&script), Vec::<u64>::new(), "nothing changed since the last round");

    // Item 1 changed at its source: the next round reads it again, and only it.
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(200))], "e2")));
    sync(&engine);
    assert_eq!(read(&script), [1]);
}

/// Details are read again only when the item changes (#797): nothing re-reads an unchanged item
/// on a timer, its checks or its comment count included (an open item's page reads its running
/// checks live).
#[test]
fn an_unchanged_item_is_not_read_again_however_long() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    script.details.lock().unwrap().push_back(Ok(Fetched::Fresh {
        value: facts("running"),
        validator: Some(gargouille_source::Validator("v1".into())),
    }));
    sync(&engine);
    // The round of `sync` ran on the real clock: the paused one starts just after it.
    let read_at = Instant::now();
    assert_eq!(read(&script), [1]);

    for later in [
        Duration::from_mins(11),
        Duration::from_hours(5),
        Duration::from_hours(48),
    ] {
        round(&engine, read_at + later);
        assert_eq!(read(&script), Vec::<u64>::new(), "not read again {later:?} on");
    }

    // It changes at its source: read again, with what identifies the version stored.
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(200))], "e2")));
    sync(&engine);
    let again: Vec<_> = script.details_read.lock().unwrap().drain(..).collect();
    assert_eq!(again, [(key(1), Some("v1".to_owned()))]);
}

/// A read that failed is tried again later and later, as a feed's are (`sync::backoff`: here a
/// poll interval of an hour, capped at half an hour), or once the item changes; not on every
/// round.
#[test]
fn a_failed_read_is_tried_again_later_not_on_every_round() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Other("boom".into())));
    sync(&engine);
    let failed_at = Instant::now();
    assert_eq!(read(&script), [1]);

    round(&engine, failed_at + Duration::from_mins(20));
    assert_eq!(read(&script), Vec::<u64>::new(), "not on every round");

    round(&engine, failed_at + Duration::from_mins(31));
    assert_eq!(read(&script), [1], "later");
    round(&engine, failed_at + Duration::from_hours(5));
    assert_eq!(read(&script), Vec::<u64>::new(), "read: not again");
}

/// Checks still running when an item is read are read again every ten minutes until they end
/// (#797): the rules and its brief say how they ended (checks failed, ready to merge). Once they
/// have, nothing more.
#[test]
fn running_checks_are_read_again_until_they_end() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    let checks = |status| {
        vec![Section::Checks(vec![gargouille_model::Check {
            name: "test".into(),
            status,
            conclusion: (status == gargouille_model::CheckStatus::Completed)
                .then_some(gargouille_model::CheckConclusion::Success),
            url: None,
            run_id: Some("7".into()),
            job_id: None,
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        }])]
    };
    script.details.lock().unwrap().extend([
        Ok(Fetched::Fresh {
            value: checks(gargouille_model::CheckStatus::InProgress),
            validator: Some(gargouille_source::Validator("v1".into())),
        }),
        // Ten minutes on, unchanged: still running.
        Ok(Fetched::Unchanged),
        Ok(Fetched::Fresh {
            value: checks(gargouille_model::CheckStatus::Completed),
            validator: Some(gargouille_source::Validator("v2".into())),
        }),
    ]);
    sync(&engine);
    let read_at = Instant::now();
    assert_eq!(read(&script), [1]);

    round(&engine, read_at + Duration::from_mins(9));
    assert_eq!(read(&script), Vec::<u64>::new(), "not yet");
    round(&engine, read_at + Duration::from_mins(11));
    assert_eq!(read(&script), [1], "running: ten minutes on");
    round(&engine, read_at + Duration::from_mins(22));
    assert_eq!(read(&script), [1], "still running then: again");
    assert_eq!(
        stored(&engine, 1),
        Some(checks(gargouille_model::CheckStatus::Completed))
    );

    round(&engine, read_at + Duration::from_mins(33));
    round(&engine, read_at + Duration::from_hours(5));
    assert_eq!(read(&script), Vec::<u64>::new(), "ended: not again");
}

/// What the rules say on the row follows checks that end after the item was read, though the
/// item itself does not change (#797): running, nothing found; read again once they failed, the
/// rules find it, and the row says so.
#[test]
fn the_rules_word_follows_checks_that_end_without_the_item_changing() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    // The user's own change.
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::CiFailed, Timestamp(100))], "e1")));
    let check = |status, conclusion| {
        vec![Section::Checks(vec![gargouille_model::Check {
            name: "lint".into(),
            status,
            conclusion,
            url: None,
            run_id: Some("7".into()),
            job_id: None,
            started_at: None,
            completed_at: None,
            steps: Vec::new(),
        }])]
    };
    script.details.lock().unwrap().extend([
        Ok(Fetched::Fresh {
            value: check(gargouille_model::CheckStatus::InProgress, None),
            validator: None,
        }),
        Ok(Fetched::Fresh {
            value: check(
                gargouille_model::CheckStatus::Completed,
                Some(gargouille_model::CheckConclusion::Failure),
            ),
            validator: None,
        }),
    ]);
    sync(&engine);
    let read_at = Instant::now();
    let rule = |engine: &Engine| {
        block_on(engine.inbox(InboxQuery::default())).unwrap().rows[0]
            .brief
            .as_ref()
            .and_then(|brief| brief.rule)
    };
    assert_ne!(rule(&engine), Some(crate::BriefRule::ChecksFailed), "still running");

    round(&engine, read_at + Duration::from_mins(11));
    block_on(engine.retry_briefs()).unwrap();

    assert_eq!(
        rule(&engine),
        Some(crate::BriefRule::ChecksFailed),
        "the row says it now"
    );
}

#[test]
fn an_unchanged_answer_writes_nothing_and_keeps_what_is_stored() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    script.details.lock().unwrap().extend([
        Ok(Fetched::Fresh {
            value: facts("green"),
            validator: Some(gargouille_source::Validator("v1".into())),
        }),
        Ok(Fetched::Unchanged),
    ]);
    sync(&engine);
    drop(engine);
    // Started again: each item is read once more, with what identifies the version stored.
    let engine = start_idle(&dir, &script);
    block_on(engine.ready()).unwrap();
    let mut changes = engine.changes();

    round(&engine, Instant::now());

    let asked: Vec<_> = script.details_read.lock().unwrap().drain(..).collect();
    assert_eq!(asked[1], (key(1), Some("v1".to_owned())), "a conditional read");
    let details_told = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .any(|change| change.entity == Changed::Details);
    assert!(!details_told, "nothing written, nothing published");
    assert_eq!(stored(&engine, 1), Some(facts("green")));
}

#[test]
fn a_spent_quota_stops_the_round_keeps_what_is_stored_and_waits_for_the_reset() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::ReviewRequested, Timestamp(200)),
        ],
        "e1",
    )));
    sync(&engine);
    let mut first = read(&script);
    first.sort_unstable();
    assert_eq!(first, [1, 2]);
    // Both change.
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(300)),
            entry(2, Reason::ReviewRequested, Timestamp(400)),
        ],
        "e2",
    )));
    let reset_at = Timestamp(Timestamp::now().0 + 3_600_000);
    script.details.lock().unwrap().push_back(Err(SourceError::RateLimited {
        reset_at: Some(reset_at),
    }));
    let now = Instant::now();

    sync(&engine);
    assert_eq!(read(&script), [2], "the newest first; the quota spent, the round stops");
    assert!(stored(&engine, 1).is_some() && stored(&engine, 2).is_some(), "kept");

    round(&engine, now + Duration::from_mins(5));
    assert_eq!(read(&script), Vec::<u64>::new(), "waits for the quota's reset");

    round(&engine, now + Duration::from_mins(75));
    let mut after = read(&script);
    after.sort_unstable();
    assert_eq!(after, [1, 2], "after the reset");
}

#[test]
fn an_unreachable_source_stops_the_round_and_the_next_tries_again() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::ReviewRequested, Timestamp(200)),
        ],
        "e1",
    )));
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Unreachable("VPN down".into())));
    sync(&engine);
    assert_eq!(read(&script), [2], "offline: the round stops");
    assert!(stored(&engine, 2).is_none());

    sync(&engine);
    let mut again = read(&script);
    again.sort_unstable();
    assert_eq!(again, [1, 2], "the next round tries again");
}

#[test]
fn items_leaving_needs_me_or_closing_are_not_read_again() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::ReviewRequested, Timestamp(100)),
            entry(3, Reason::ReviewRequested, Timestamp(100)),
        ],
        "e1",
    )));
    sync(&engine);
    assert_eq!(read(&script).len(), 3);

    block_on(engine.set_care(key(1), Some(Care::Later))).unwrap();
    block_on(engine.mark_done(key(3), Origin::Click)).unwrap();
    let mut merged = entry(2, Reason::ReviewRequested, Timestamp(200));
    merged.item.state = ItemState::Merged;
    script.polls.lock().unwrap().push_back(Ok(poll(vec![merged], "e2")));
    sync(&engine);
    round(&engine, Instant::now() + Duration::from_hours(1));

    assert_eq!(read(&script), Vec::<u64>::new());
}

#[test]
fn a_low_quota_is_left_to_what_the_user_does() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    let mut low = poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1");
    low.quota = Some(Quota {
        remaining: 100,
        limit: 5000,
        reset_at: None,
    });
    script.polls.lock().unwrap().push_back(Ok(low));

    sync(&engine);

    assert_eq!(read(&script), Vec::<u64>::new());
}

#[test]
fn a_round_reads_a_bounded_number_of_items_the_newest_first() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    let many = crate::details::MAX_PER_ROUND as u64 + 5;
    script.polls.lock().unwrap().push_back(Ok(poll(
        (1..=many)
            .map(|number| {
                entry(
                    number,
                    Reason::ReviewRequested,
                    Timestamp(i64::try_from(number).unwrap()),
                )
            })
            .collect(),
        "e1",
    )));

    sync(&engine);
    let first = read(&script);
    assert_eq!(first.len(), crate::details::MAX_PER_ROUND);
    assert_eq!(first[0], many, "the newest first");

    sync(&engine);
    let mut rest = read(&script);
    rest.sort_unstable();
    assert_eq!(rest, [1, 2, 3, 4, 5], "the others on the next round");
}

#[test]
fn opening_an_item_counts_as_a_read() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    *script.in_background.lock().unwrap() = false;
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    sync(&engine);
    assert_eq!(read(&script), Vec::<u64>::new(), "a kind that does not ask is not read");
    *script.in_background.lock().unwrap() = true;

    block_on(engine.refresh_details(key(1))).unwrap();
    assert_eq!(read(&script), [1]);
    round(&engine, Instant::now() + Duration::from_mins(1));

    assert_eq!(read(&script), Vec::<u64>::new(), "just read");
}

#[test]
fn rounds_started_together_read_each_item_once() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::ReviewRequested, Timestamp(200)),
        ],
        "e1",
    )));
    *script.in_background.lock().unwrap() = false;
    sync(&engine);
    *script.in_background.lock().unwrap() = true;
    let (open, gate) = futures::channel::oneshot::channel();
    *script.details_gate.lock().unwrap() = Some(gate);
    let at = Instant::now();
    let spawn_round = || {
        engine.spawn(move |shared| {
            Box::pin(async move {
                crate::details::round(&shared, at).await;
                Ok(())
            })
        })
    };

    // A feed read wakes the background round while `sync_once` runs its own.
    let first = spawn_round();
    super::eventually(|| script.details_read.lock().unwrap().len() == 1);
    let second = spawn_round();
    std::thread::sleep(Duration::from_millis(200));
    open.send(()).unwrap();
    block_on(first).unwrap();
    block_on(second).unwrap();

    let mut reads = read(&script);
    reads.sort_unstable();
    assert_eq!(reads, [1, 2], "each item once");
}

#[test]
fn a_quota_said_to_reset_already_still_waits_a_poll_interval() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::ReviewRequested, Timestamp(200)),
        ],
        "e1",
    )));
    script.details.lock().unwrap().push_back(Err(SourceError::RateLimited {
        reset_at: Some(Timestamp(Timestamp::now().0 - 1_000)),
    }));
    sync(&engine);
    assert_eq!(read(&script), [2]);

    round(&engine, Instant::now() + Duration::from_secs(1));

    assert_eq!(read(&script), Vec::<u64>::new(), "not at once again");
}

#[test]
fn a_refused_token_stops_the_round() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, Timestamp(100)),
            entry(2, Reason::ReviewRequested, Timestamp(200)),
        ],
        "e1",
    )));
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Unauthorized("bad credentials".into())));

    sync(&engine);

    assert_eq!(read(&script), [2], "one refused request, not one per item");
}

/// Details whose reviews are `reviews`: (reviewer, verdict, the user's, out of date).
fn reviews(reviews: &[(&str, ReviewState, bool, bool)]) -> Fetched<Vec<Section>> {
    Fetched::Fresh {
        value: vec![Section::Reviews(
            reviews
                .iter()
                .map(|&(reviewer, state, mine, outdated)| Review {
                    reviewer: reviewer.into(),
                    state,
                    body: None,
                    at: None,
                    mine,
                    outdated,
                    avatar: None,
                })
                .collect::<Vec<_>>()
                .into(),
        )],
        validator: None,
    }
}

/// Item `number` as the inbox has it: its care, and why when its reviews decided.
fn attention(engine: &Engine, number: u64) -> (Care, Option<Why>) {
    let row = block_on(engine.inbox(InboxQuery::default()))
        .unwrap()
        .rows
        .into_iter()
        .find(|row| row.item.key == key(number))
        .expect("in the inbox");
    (row.care, row.why)
}

/// The feed says `entry` changed, its details then say `details`: a sync and its round.
fn changed(engine: &Engine, script: &Script, entry: gargouille_model::FeedEntry, details: Fetched<Vec<Section>>) {
    let etag = format!("e{}", entry.item.updated_at.0);
    script.polls.lock().unwrap().push_back(Ok(poll(vec![entry], &etag)));
    script.details.lock().unwrap().push_back(Ok(details));
    sync(engine);
}

#[test]
fn a_review_asked_of_my_team_needs_me_until_i_give_it_and_again_when_asked_again() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);

    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(100)),
        reviews(&[("@core", ReviewState::Requested, true, false)]),
    );
    assert_eq!(attention(&engine, 1), (Care::NeedsMe, Some(Why::ReviewRequested)));

    // I reviewed: the change moved on at its source, and its reviews say so.
    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(200)),
        reviews(&[("me", ReviewState::Approved, true, false)]),
    );
    assert_eq!(attention(&engine, 1), (Care::Later, Some(Why::ReviewNoLongerPending)));
    assert_eq!(read(&script).len(), 2);

    // Asked again: until its reviews are read again, the feed's reason decides; the round reads
    // them at once.
    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(300)),
        reviews(&[("me", ReviewState::Requested, true, true)]),
    );
    assert_eq!(read(&script), [1], "read again: it changed");
    assert_eq!(attention(&engine, 1), (Care::NeedsMe, Some(Why::ReviewRequested)));
}

#[test]
fn my_approval_made_out_of_date_by_a_push_needs_me_until_i_approve_again_or_mark_it_done() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);

    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(100)),
        reviews(&[("me", ReviewState::Approved, true, false)]),
    );
    assert_eq!(attention(&engine, 1), (Care::Later, Some(Why::ReviewNoLongerPending)));

    // Pushed: my approval is on an earlier commit, no review asked of me.
    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(200)),
        reviews(&[("me", ReviewState::Approved, true, true)]),
    );
    assert_eq!(attention(&engine, 1), (Care::NeedsMe, Some(Why::ApprovalReset)));

    // Approved again on the head: it leaves.
    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(300)),
        reviews(&[("me", ReviewState::Approved, true, false)]),
    );
    assert_eq!(attention(&engine, 1), (Care::Later, Some(Why::ReviewNoLongerPending)));

    // Pushed again, then marked done: it leaves, and stays out until the source changes it.
    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(400)),
        reviews(&[("me", ReviewState::Approved, true, true)]),
    );
    assert_eq!(attention(&engine, 1), (Care::NeedsMe, Some(Why::ApprovalReset)));
    block_on(engine.mark_done(key(1), Origin::Click)).unwrap();
    sync(&engine);
    let open = block_on(engine.inbox(InboxQuery::default())).unwrap().rows;
    assert!(open.iter().all(|row| row.item.key != key(1)), "done");
}

#[test]
fn my_change_pushed_past_a_request_for_changes_waits_until_a_reviewer_answers() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    // My change (the fake's account is `me`), where someone mentioned me.
    let mine = |at| {
        let mut entry = entry(2, Reason::Mention, Timestamp(at));
        entry.item.author = Some("me".into());
        entry
    };

    changed(
        &engine,
        &script,
        mine(100),
        reviews(&[("bob", ReviewState::ChangesRequested, false, false)]),
    );
    assert_eq!(
        attention(&engine, 2),
        (Care::NeedsMe, None),
        "bob asks for changes: my move"
    );

    // Pushed: bob's request is on an earlier commit.
    changed(
        &engine,
        &script,
        mine(200),
        reviews(&[("bob", ReviewState::ChangesRequested, false, true)]),
    );
    assert_eq!(attention(&engine, 2), (Care::Later, Some(Why::WaitingOnReviewers)));

    // Bob answers on the new head.
    changed(
        &engine,
        &script,
        mine(300),
        reviews(&[("bob", ReviewState::ChangesRequested, false, false)]),
    );
    assert_eq!(attention(&engine, 2), (Care::NeedsMe, None));
}

#[test]
fn reviews_read_before_the_item_changed_do_not_decide() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    changed(
        &engine,
        &script,
        entry(1, Reason::ReviewRequested, Timestamp(100)),
        reviews(&[("me", ReviewState::Approved, true, false)]),
    );
    assert_eq!(attention(&engine, 1).0, Care::Later);

    // It changed; its details are not read (they are read for what needs me only, and the
    // source could not be asked): the feed's reason decides until they are.
    *script.in_background.lock().unwrap() = false;
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(200))], "e2")));
    sync(&engine);
    assert_eq!(attention(&engine, 1), (Care::NeedsMe, None));
}

#[test]
fn the_comments_folded_or_opened_are_read_with_their_item_and_told_as_its_discussion_only() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    sync(&engine);
    let folds = |engine: &Engine| block_on(engine.item(key(1))).unwrap().unwrap().folds;
    assert_eq!(folds(&engine), [], "none chosen: each as it starts");

    let mut changes = changes_from_now(&engine);
    let opened = CommentFold {
        comment: "2048".into(),
        folded: false,
    };
    block_on(engine.set_comment_folded(key(1), opened.clone())).unwrap();
    let commit = block_on(changes.recv()).unwrap();
    assert_eq!(
        commit
            .changes
            .iter()
            .map(|change| (change.entity, change.key.clone()))
            .collect::<Vec<_>>(),
        [(Changed::Discussion, key(1).to_string())],
        "only what shows its discussion reads it again: not the inbox, the views or searches"
    );
    assert_eq!(folds(&engine), [opened]);
}
