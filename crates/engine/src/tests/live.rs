//! An item shown has its running checks read again (#299): every few seconds while it is shown,
//! until a while after it no longer is; one watcher per item, none past a spent quota or with
//! the source out of reach.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use gargouille_model::{Check, CheckConclusion, CheckStatus, CheckStep, Reason, Section, Timestamp};
use gargouille_source::{Error as SourceError, Fetched, Validator};

use super::{Script, TempDir, changes_from_now, entry, key, launched, poll, start_idle};
use crate::Engine;
use crate::live::{IDLE, LINGER, Next};

const EVERY: Duration = Duration::from_secs(10);

fn check(name: &str, status: CheckStatus, steps: Vec<CheckStep>) -> Check {
    Check {
        name: name.into(),
        status,
        conclusion: (status == CheckStatus::Completed).then_some(CheckConclusion::Success),
        url: None,
        run_id: Some("900".into()),
        job_id: Some(format!("{name}-job")),
        started_at: Some(Timestamp(1_000)),
        completed_at: None,
        steps,
    }
}

fn step(name: &str, status: CheckStatus) -> CheckStep {
    CheckStep {
        name: name.into(),
        status,
        conclusion: (status == CheckStatus::Completed).then_some(CheckConclusion::Success),
    }
}

/// An engine whose item 1 has a running check, stored; its source re-reads running checks every
/// ten seconds.
fn engine(dir: &TempDir, status: CheckStatus) -> (Arc<Script>, Engine) {
    engine_with(dir, vec![check("test", status, Vec::new())])
}

/// An engine whose item 1 has `checks`, stored; its source re-reads running checks every ten
/// seconds.
fn engine_with(dir: &TempDir, checks: Vec<Check>) -> (Arc<Script>, Engine) {
    let script = Arc::new(Script::default());
    *script.live_every.lock().unwrap() = Some(EVERY);
    *script.details_always.lock().unwrap() = Some(vec![Section::Checks(checks)]);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    let engine = start_idle(dir, &script);
    // A connection tried starts the watchers that ended again: the test ticks its own.
    launched(&engine);
    block_on(engine.sync_once()).unwrap();
    block_on(engine.refresh_details(key(1))).unwrap();
    script.details_read.lock().unwrap().clear();
    (script, engine)
}

/// One tick of item 1's latest watcher, at `at` on a clock that does not move by itself.
fn tick(engine: &Engine, at: Instant) -> Next {
    let generation = GENERATION.with(std::cell::Cell::get);
    block_on(
        engine.spawn(move |shared| {
            Box::pin(async move { Ok(crate::live::tick(&shared, &key(1), generation, at).await) })
        }),
    )
    .unwrap()
}

thread_local! {
    /// The generation of the last watcher [`hold`] started.
    static GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Item 1 shown by one more panel, without the watcher's own loop: the test ticks it. Whether a
/// loop was to start.
fn hold(engine: &Engine) -> bool {
    let started = block_on(engine.spawn(|shared| Box::pin(async move { Ok(shared.live.hold(&key(1))) }))).unwrap();
    if let Some(generation) = started {
        GENERATION.with(|cell| cell.set(generation));
    }
    started.is_some()
}

/// One panel showing item 1 stops, at `at`.
fn release(engine: &Engine, at: Instant) {
    block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            shared.live.release(&key(1), at);
            Ok(())
        })
    }))
    .unwrap();
}

fn live_reads(script: &Script) -> Vec<Option<String>> {
    script
        .live_read
        .lock()
        .unwrap()
        .drain(..)
        .map(|(_, validator)| validator)
        .collect()
}

fn stored_checks(engine: &Engine) -> Vec<Check> {
    block_on(engine.item(key(1)))
        .unwrap()
        .unwrap()
        .sections
        .unwrap_or_default()
        .into_iter()
        .find_map(|section| match section {
            Section::Checks(checks) => Some(checks),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn a_shown_items_running_checks_are_read_every_ten_seconds_until_a_while_after_it_is_hidden() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    let steps = vec![
        step("Set up", CheckStatus::Completed),
        step("Run tests", CheckStatus::InProgress),
    ];
    script.live_checks.lock().unwrap().push_back(Ok(Fetched::Fresh {
        value: vec![check("test", CheckStatus::InProgress, steps.clone())],
        validator: Some(Validator("j1".into())),
    }));
    let mut changes = changes_from_now(&engine);
    let start = Instant::now();

    assert!(hold(&engine), "the first panel starts its watcher");
    assert_eq!(tick(&engine, start), Next::After(EVERY));
    assert_eq!(live_reads(&script), [None]);
    assert_eq!(stored_checks(&engine)[0].steps, steps, "its steps, stored");
    let published = std::iter::from_fn(|| changes.try_recv().ok())
        .flat_map(|commit| commit.changes)
        .any(|change| change.entity == crate::Changed::Details);
    assert!(published, "and published, so the panel updates");

    assert_eq!(tick(&engine, start + EVERY), Next::After(EVERY));
    assert_eq!(
        live_reads(&script),
        [Some("j1".to_owned())],
        "conditional on the last read"
    );
    assert!(changes.try_recv().is_err(), "unchanged: nothing written");

    let hidden = start + EVERY * 2;
    release(&engine, hidden);
    assert!(!block_on(async { engine.watching(&key(1)) }), "nobody shows it");
    assert_eq!(tick(&engine, hidden + Duration::from_secs(5)), Next::After(EVERY));
    assert_eq!(live_reads(&script).len(), 1, "still read for a while: it may come back");
    assert_eq!(tick(&engine, hidden + LINGER), Next::Stop);
    assert_eq!(live_reads(&script), Vec::<Option<String>>::new(), "then never again");
}

#[test]
fn an_item_has_one_watcher_whatever_shows_it() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    let start = Instant::now();
    assert!(hold(&engine));
    assert!(!hold(&engine), "a second panel shares the watcher");
    release(&engine, start);
    assert!(engine.watching(&key(1)), "the other panel still shows it");
    assert_eq!(tick(&engine, start + LINGER * 2), Next::After(EVERY));
    assert_eq!(live_reads(&script).len(), 1);
}

#[test]
fn nothing_running_reads_nothing() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::Completed);
    assert!(hold(&engine));
    assert_eq!(tick(&engine, Instant::now()), Next::After(IDLE));
    assert_eq!(live_reads(&script), Vec::<Option<String>>::new());
    assert!(script.details_read.lock().unwrap().is_empty());
}

#[test]
fn a_check_that_ends_has_the_whole_details_read_again() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    script.live_checks.lock().unwrap().push_back(Ok(Fetched::Fresh {
        value: vec![check("test", CheckStatus::Completed, Vec::new())],
        validator: None,
    }));
    assert!(hold(&engine));
    assert_eq!(tick(&engine, Instant::now()), Next::After(EVERY));
    assert_eq!(
        script.details_read.lock().unwrap().len(),
        1,
        "the merge box and the reviews may have changed with it"
    );
}

#[test]
fn a_spent_quota_stops_the_watcher_and_the_next_one_waits_for_the_reset() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    script
        .live_checks
        .lock()
        .unwrap()
        .push_back(Err(SourceError::RateLimited { reset_at: None }));
    let start = Instant::now();
    assert!(hold(&engine));
    assert_eq!(tick(&engine, start), Next::Stop);
    assert_eq!(live_reads(&script).len(), 1);

    // Shown again before the reset: watched, but nothing read.
    assert!(hold(&engine), "a stopped watcher starts again");
    assert_eq!(tick(&engine, start + EVERY), Next::After(EVERY));
    assert_eq!(
        live_reads(&script),
        Vec::<Option<String>>::new(),
        "the quota is the user's"
    );
}

#[test]
fn the_source_out_of_reach_stops_the_watcher() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    script
        .live_checks
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Unreachable("offline".into())));
    assert!(hold(&engine));
    assert_eq!(tick(&engine, Instant::now()), Next::Stop);
    assert_eq!(live_reads(&script).len(), 1);
}

#[test]
fn a_watch_reads_on_its_own_and_stops_being_held_when_dropped() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    *script.live_every.lock().unwrap() = Some(Duration::from_millis(20));
    let watch = engine.watch_details(key(1));
    let deadline = Instant::now() + Duration::from_secs(10);
    while script.live_read.lock().unwrap().len() < 2 {
        assert!(Instant::now() < deadline, "read again on its own");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(engine.watching(&key(1)));
    drop(watch);
    assert!(!engine.watching(&key(1)), "the panel gone, nobody shows it");
}

#[test]
fn an_item_shown_before_its_details_are_read_is_looked_at_again_soon() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    *script.live_every.lock().unwrap() = Some(EVERY);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(100))], "e1")));
    let engine = start_idle(&dir, &script);
    // Its details are read only when it is opened: not yet.
    block_on(engine.sync_once()).unwrap();
    assert!(hold(&engine));
    assert_eq!(
        tick(&engine, Instant::now()),
        Next::After(crate::live::UNREAD),
        "the panel's own read is under way"
    );
}

fn ended(name: &str) -> Check {
    Check {
        completed_at: Some(Timestamp(2_000)),
        ..check(name, CheckStatus::Completed, Vec::new())
    }
}

#[test]
fn a_check_that_ends_is_stored_ended_even_when_the_whole_details_are_unchanged() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    script.live_checks.lock().unwrap().push_back(Ok(Fetched::Fresh {
        value: vec![ended("test")],
        validator: Some(Validator("j1".into())),
    }));
    // The pull request and its check runs still answer 304: their ETags lag behind the job.
    script.details.lock().unwrap().push_back(Ok(Fetched::Unchanged));
    assert!(hold(&engine));
    assert_eq!(tick(&engine, Instant::now()), Next::After(EVERY));
    assert_eq!(script.details_read.lock().unwrap().len(), 1, "read whole");
    assert_eq!(
        stored_checks(&engine)[0].status,
        CheckStatus::Completed,
        "not left running for good"
    );
}

#[test]
fn a_whole_read_after_a_check_ends_keeps_the_steps_and_the_next_live_read_conditional() {
    let dir = TempDir::new();
    let (script, engine) = engine_with(
        &dir,
        vec![
            check("test", CheckStatus::InProgress, Vec::new()),
            check("lint", CheckStatus::InProgress, Vec::new()),
        ],
    );
    let steps = vec![step("Run", CheckStatus::InProgress)];
    script.live_checks.lock().unwrap().extend([
        Ok(Fetched::Fresh {
            value: vec![ended("test"), check("lint", CheckStatus::InProgress, steps.clone())],
            validator: Some(Validator("j2".into())),
        }),
        Ok(Fetched::Unchanged),
    ]);
    // The whole read gives the running checks' steps, as every kind's details do.
    *script.details_always.lock().unwrap() = Some(vec![Section::Checks(vec![
        ended("test"),
        check("lint", CheckStatus::InProgress, steps.clone()),
    ])]);
    let start = Instant::now();
    assert!(hold(&engine));
    // `test` ended: the whole details are read again, and `lint` keeps its steps.
    assert_eq!(tick(&engine, start), Next::After(EVERY));
    assert_eq!(script.details_read.lock().unwrap().len(), 1, "read whole");
    assert_eq!(stored_checks(&engine)[1].steps, steps, "read whole, steps kept");
    assert_eq!(tick(&engine, start + EVERY), Next::After(EVERY));
    assert_eq!(
        live_reads(&script),
        [None, Some("j2".to_owned())],
        "conditional on the jobs read: a 304 keeps the steps stored (#907)"
    );
    assert_eq!(stored_checks(&engine)[1].steps, steps, "two successive reads keep them");
}

#[test]
fn an_earlier_run_of_the_same_name_does_not_count_as_ended() {
    let dir = TempDir::new();
    let old = Check {
        job_id: Some("old-job".into()),
        ..ended("test")
    };
    let (script, engine) = engine_with(
        &dir,
        vec![old.clone(), check("test", CheckStatus::InProgress, Vec::new())],
    );
    let steps = vec![step("Run", CheckStatus::InProgress)];
    script.live_checks.lock().unwrap().push_back(Ok(Fetched::Fresh {
        value: vec![old, check("test", CheckStatus::InProgress, steps)],
        validator: None,
    }));
    assert!(hold(&engine));
    assert_eq!(tick(&engine, Instant::now()), Next::After(EVERY));
    assert_eq!(
        script.details_read.lock().unwrap().len(),
        0,
        "the rerun still runs: nothing ended"
    );
    assert_eq!(stored_checks(&engine)[1].steps.len(), 1);
}

/// Item 1 changed at its source since its details were read (a turn's end read it again, #925):
/// updated at 200.
fn changed(engine: &Engine, script: &Script) {
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(200))], "e2")));
    block_on(engine.sync_once()).unwrap();
}

#[test]
fn a_shown_item_changed_since_its_details_were_read_has_them_read_on_the_next_tick() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::Completed);
    assert!(hold(&engine));
    let start = Instant::now();
    assert_eq!(tick(&engine, start), Next::After(IDLE));
    assert!(
        script.details_read.lock().unwrap().is_empty(),
        "unchanged: nothing read"
    );

    changed(&engine, &script);
    assert_eq!(tick(&engine, start + IDLE), Next::After(IDLE));
    assert_eq!(
        script.details_read.lock().unwrap().drain(..).count(),
        1,
        "read whole, at once"
    );
    assert_eq!(tick(&engine, start + IDLE * 2), Next::After(IDLE));
    assert!(
        script.details_read.lock().unwrap().is_empty(),
        "read at the item's version now: not again"
    );
}

#[test]
fn a_shown_item_changed_since_is_not_read_while_the_quota_is_spent() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::Completed);
    changed(&engine, &script);
    let now = Instant::now();
    block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            crate::details::pause_until_reset(&shared, "fake", None, now);
            Ok(())
        })
    }))
    .unwrap();
    assert!(hold(&engine));
    assert_eq!(tick(&engine, now), Next::After(IDLE));
    assert!(
        script.details_read.lock().unwrap().is_empty(),
        "the quota is the user's"
    );
}

#[test]
fn a_shown_item_changed_since_whose_read_fails_is_not_read_on_every_tick() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::Completed);
    changed(&engine, &script);
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Other("the forge answered nonsense".into())));
    assert!(hold(&engine));
    let start = Instant::now();
    assert_eq!(tick(&engine, start), Next::After(IDLE));
    assert_eq!(script.details_read.lock().unwrap().drain(..).count(), 1);
    assert_eq!(tick(&engine, start + IDLE), Next::After(IDLE));
    assert!(
        script.details_read.lock().unwrap().is_empty(),
        "tried again later and later, as a background read is"
    );
}

/// Item 1's details' version and read time, as stored.
fn freshness(engine: &Engine) -> Option<(Timestamp, Timestamp)> {
    block_on(engine.spawn(|shared| {
        Box::pin(async move { shared.store(|store| store.read(|r| r.details_freshness(&key(1)))).await })
    }))
    .unwrap()
}

#[test]
fn checks_read_live_while_the_whole_read_backs_off_keep_the_details_stale() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::InProgress);
    changed(&engine, &script);
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Other("the forge answered nonsense".into())));
    let steps = vec![step("Run tests", CheckStatus::InProgress)];
    script.live_checks.lock().unwrap().push_back(Ok(Fetched::Fresh {
        value: vec![check("test", CheckStatus::InProgress, steps.clone())],
        validator: None,
    }));
    let before = freshness(&engine);
    assert_eq!(before.map(|(version, _)| version), Some(Timestamp(100)));
    assert!(hold(&engine));
    let start = Instant::now();
    assert_eq!(tick(&engine, start), Next::After(EVERY));
    assert_eq!(script.details_read.lock().unwrap().drain(..).count(), 1, "failed");

    assert_eq!(tick(&engine, start + EVERY), Next::After(EVERY));
    assert_eq!(live_reads(&script).len(), 1, "its checks still read live");
    assert_eq!(stored_checks(&engine)[0].steps, steps);
    assert_eq!(
        freshness(&engine),
        before,
        "the other sections are still the version 100's: stale, read when"
    );

    assert_eq!(tick(&engine, start + Duration::from_hours(2)), Next::After(EVERY));
    assert_eq!(
        script.details_read.lock().unwrap().drain(..).count(),
        1,
        "read whole again once the wait is over"
    );
    assert_eq!(freshness(&engine).map(|(version, _)| version), Some(Timestamp(200)));
}

#[test]
fn a_failed_read_of_a_shown_item_that_does_not_need_me_still_waits_after_a_round() {
    let dir = TempDir::new();
    let (script, engine) = engine(&dir, CheckStatus::Completed);
    changed(&engine, &script);
    block_on(engine.set_care(key(1), Some(gargouille_model::Care::Later))).unwrap();
    script
        .details
        .lock()
        .unwrap()
        .push_back(Err(SourceError::Other("the forge answered nonsense".into())));
    assert!(hold(&engine));
    let start = Instant::now();
    assert_eq!(tick(&engine, start), Next::After(IDLE));
    assert_eq!(script.details_read.lock().unwrap().drain(..).count(), 1, "failed");
    block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            crate::details::round(&shared, start).await;
            Ok(())
        })
    }))
    .unwrap();
    assert_eq!(tick(&engine, start + IDLE), Next::After(IDLE));
    assert!(
        script.details_read.lock().unwrap().is_empty(),
        "the background round, which reads what needs me only, forgets nothing of it"
    );
}
