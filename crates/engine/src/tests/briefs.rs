//! Briefs (#41): the rules first, then the `brief` role's model with a schema, then the guard.
//! Without a model only the rules run; an item is briefed again only when it changes, a few per
//! round; what the user does with a brief is recorded. Recorded model answers, a fake source: no
//! network, no real key.

use std::sync::Arc;

use futures::executor::block_on;
use gargouille_model::{
    Action, Check, CheckConclusion, CheckStatus, ItemKey, Reason, Review, ReviewState, Section, Timestamp,
};
use gargouille_source::http::{Method, Response};
use gargouille_source::replay::ok;
use serde_json::{Value, json};

use super::providers::{KEY, Keys, Provider, Reach};
use super::{FakeKind, SOURCES, Script, TempDir, entry, key, poll};
use crate::{
    AgentsConfig, BriefGroup, BriefOutcome, BriefRule, BriefsStatus, Engine, EngineOptions, InboxQuery, InboxRow,
    ItemBrief, SourcesConfig, Suggested, TokenStore,
};

const MODELS: &str =
    "[models]\nbrief = { provider = \"company\", model = \"claude-haiku-5-5\", form = \"anthropic\" }\n";

/// `providers.toml` with the company's provider, and `models`.
fn providers(dir: &TempDir, models: &str) {
    std::fs::write(
        dir.0.join("providers.toml"),
        format!(
            "version = 1\n\n[[provider]]\nid = \"company\"\nname = \"Company\"\nurl = \"https://litellm.example.com\"\nforms = [\"anthropic\"]\n\n{models}"
        ),
    )
    .unwrap();
}

/// An engine on the fake source, its model calls going to `provider`.
fn start(dir: &TempDir, script: &Arc<Script>, provider: &Arc<Provider>) -> Engine {
    let keys = Arc::new(Keys::default());
    keys.0.lock().unwrap().insert("provider/company".into(), KEY.into());
    keys.0.lock().unwrap().insert("fake".into(), "read-token".into());
    Engine::start(EngineOptions {
        database: dir.0.join("gargouille.db"),
        sources: SourcesConfig::parse(SOURCES).unwrap(),
        agents: AgentsConfig::default(),
        providers: dir.0.join("providers.toml"),
        llm: Arc::new(Reach(Arc::clone(provider))),
        kinds: vec![Arc::new(FakeKind(Arc::clone(script)))],
        tokens: keys as Arc<dyn TokenStore>,
        poll_interval: std::time::Duration::from_secs(3600),
        git: crate::GitOptions::new(dir.0.join("data")),
        avatars: dir.0.join("avatars"),
        images: dir.0.join("images"),
        pictures: Arc::new(super::Offline),
        programs: gargouille_platform::Programs::fixed(gargouille_platform::ProgramPath::from_env()),
    })
    .unwrap()
}

/// The model's answer `value`, in Anthropic's form.
fn answer(value: &Value) -> Response {
    ok(
        &json!({
            "content": [{"type": "text", "text": value.to_string()}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1000, "output_tokens": 100}
        })
        .to_string(),
        &[],
    )
}

fn written(title: &str, group: &str, actions: &Value) -> Value {
    json!({
        "title": title,
        "body": "The lint fails on a renamed task.",
        "why": "Why it is here: it is your change.",
        "group": group,
        "actions": actions
    })
}

/// Checks failed on the head commit.
fn failed() -> Vec<Section> {
    vec![Section::Checks(vec![Check {
        name: "lint".into(),
        status: CheckStatus::Completed,
        conclusion: Some(CheckConclusion::Failure),
        url: None,
        run_id: Some("7".into()),
        job_id: None,
        started_at: None,
        completed_at: None,
        steps: Vec::new(),
    }])]
}

/// The source lists `numbers` as review requests, their details `sections`, offering a rerun.
fn script(numbers: &[u64], sections: Vec<Section>) -> Arc<Script> {
    let script = Arc::new(Script::default());
    *script.in_background.lock().unwrap() = true;
    *script.details_always.lock().unwrap() = Some(sections);
    *script.actions.lock().unwrap() = Some(vec![
        Action::MarkDone,
        Action::Comment { body: String::new() },
        Action::RerunFailed { run_id: "7".into() },
    ]);
    let entries = numbers
        .iter()
        .map(|&number| {
            entry(
                number,
                Reason::ReviewRequested,
                Timestamp(100 + i64::try_from(number).unwrap()),
            )
        })
        .collect();
    script.polls.lock().unwrap().push_back(Ok(poll(entries, "e1")));
    script
}

fn sync(engine: &Engine) {
    block_on(engine.sync_once()).unwrap();
}

fn rows(engine: &Engine) -> Vec<InboxRow> {
    list(engine).rows
}

fn list(engine: &Engine) -> crate::InboxList {
    block_on(engine.inbox(InboxQuery::default())).unwrap()
}

fn row(engine: &Engine, number: u64) -> InboxRow {
    rows(engine)
        .into_iter()
        .find(|row| row.item.key == key(number))
        .unwrap()
}

#[test]
fn without_a_model_only_the_rules_run_and_nothing_is_sent() {
    let dir = TempDir::new();
    providers(&dir, "");
    let provider = Arc::new(Provider::default());
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);

    let brief = row(&engine, 1).brief.expect("the rules' brief");
    assert_eq!(brief.rule, Some(BriefRule::ReviewRequested));
    assert_eq!(brief.group, Some(BriefGroup::NeedsYou));
    assert_eq!(brief.written, None, "no model, no text");
    assert!(provider.reached.lock().unwrap().is_empty());
    assert_eq!(engine.shared.store.read(|r| r.llm_calls(10)).unwrap(), []);
}

#[test]
fn a_model_writes_the_brief_its_actions_are_the_offered_ones_and_its_cost_is_linked() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written(
            "Checks failed on a renamed task",
            "needs_you",
            &json!([{"id": "rerun_failed", "primary": true}]),
        )),
    );
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);

    let brief = row(&engine, 1).brief.expect("a brief");
    let text = brief.written.clone().expect("the model's text");
    assert_eq!(text.title, "Checks failed on a renamed task");
    assert_eq!(text.why, "Why it is here: it is your change.");
    assert_eq!(text.model, "claude-haiku-5-5");
    assert_eq!(brief.rule, Some(BriefRule::ReviewRequested), "the rules ran first");
    assert_eq!(
        brief.actions,
        [Suggested {
            actions: vec![Action::RerunFailed { run_id: "7".into() }],
            primary: true
        }]
    );
    let sent = provider.anthropic.sent();
    assert_eq!(sent.len(), 1);
    let body = sent[0].body.as_ref().unwrap().to_string();
    assert!(
        body.contains("<untrusted kind=\\\"title\\\""),
        "the forge's text is fenced"
    );
    assert!(!body.contains("\\\"comment\\\""), "a comment is never offered");
    let stored = engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    let calls = engine.shared.store.read(|r| r.llm_calls(10)).unwrap();
    assert_eq!(stored.call, Some(calls[0].call), "its cost is linked");
    assert_eq!(stored.written.unwrap().prompt_version, gargouille_brief::PROMPT_VERSION);

    // Nothing changed: no new call (the replay has no answer left: one would fail the test).
    sync(&engine);
    assert_eq!(provider.anthropic.sent().len(), 1);
    assert_eq!(row(&engine, 1).brief.unwrap().id, brief.id);
}

#[test]
fn an_answer_the_guard_refuses_leaves_the_rules_brief() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("  \n ", "handled", &json!([]))),
    );
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);

    let brief = row(&engine, 1).brief.unwrap();
    assert_eq!(brief.written, None);
    assert_eq!(brief.group, Some(BriefGroup::NeedsYou), "the rules' group");
    let stored = engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    assert_eq!(stored.failure.as_deref(), Some("guard"));
    assert_eq!(stored.rejected.as_deref(), Some("the answer has no title"));
}

#[test]
fn an_answer_off_the_schema_is_no_brief_and_is_tried_again_later() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    let off = answer(&json!({"title": "No group", "body": "", "why": "", "actions": []}));
    // Asked again once on an invalid answer: both off the schema.
    provider
        .anthropic
        .on(Method::Post, "/v1/messages", off.clone())
        .on(Method::Post, "/v1/messages", off);
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);

    assert_eq!(row(&engine, 1).brief.unwrap().written, None);
    let stored = engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    assert_eq!(stored.failure.as_deref(), Some("call"));
    // Not tried again on the next round: later.
    sync(&engine);
    assert_eq!(provider.anthropic.sent().len(), 2);
}

#[test]
fn a_round_writes_every_brief_due_while_calls_are_left() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    let numbers: Vec<u64> = (1..=6).collect();
    for _ in &numbers {
        provider.anthropic.on(
            Method::Post,
            "/v1/messages",
            answer(&written("Checks failed", "needs_you", &json!([]))),
        );
    }
    let engine = start(&dir, &script(&numbers, failed()), &provider);
    sync(&engine);

    assert_eq!(provider.anthropic.sent().len(), 6, "one round");
    for number in numbers {
        let stored = engine.shared.store.read(|r| r.brief(&key(number))).unwrap().unwrap();
        assert!(stored.written.is_some(), "{number} written");
    }
    assert_eq!(
        engine.status().borrow().briefs,
        BriefsStatus::default(),
        "none left to write"
    );
}

/// The items `numbers` to brief, whose answers each wait for a permit, `sent` brief calls already
/// made today; the round runs in a thread.
fn held_round(numbers: &[u64], sent: u64) -> HeldRound {
    let groups: Vec<_> = numbers.iter().map(|&number| (number, "needs_you")).collect();
    held_round_of(script(numbers, failed()), &groups, sent)
}

/// An engine, its provider, the permits its answers wait for and its source.
type HeldRound = (
    TempDir,
    Arc<Provider>,
    Arc<tokio::sync::Semaphore>,
    Arc<Engine>,
    Arc<Script>,
);

/// [`held_round`] on `script`, the model putting each item in its group of `groups` (item number,
/// group), whatever order it is asked in.
fn held_round_of(script: Arc<Script>, groups: &[(u64, &str)], sent: u64) -> HeldRound {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    for &(number, group) in groups {
        // The prompt names its item first (`gargouille_brief::prompt`): each item its own answer.
        provider.anthropic.on_body(
            Method::Post,
            "/v1/messages",
            &format!("The item: {}.", gargouille_source::plain_reference(&key(number))),
            answer(&written("Checks failed", group, &json!([]))),
        );
    }
    let permits = Arc::new(tokio::sync::Semaphore::new(0));
    *provider.permits.lock().unwrap() = Some(Arc::clone(&permits));
    let engine = Arc::new(start(&dir, &script, &provider));
    let calls: Vec<gargouille_store::NewLlmCall> = (0..sent)
        .map(|_| gargouille_store::NewLlmCall {
            at: Timestamp::now(),
            role: "brief".into(),
            provider: "company".into(),
            form: "anthropic".into(),
            model: "claude-haiku-5-5".into(),
            mode: "schema".into(),
            input_tokens: None,
            output_tokens: None,
            duration_ms: 1,
            outcome: "ok".into(),
            error: None,
        })
        .collect();
    for call in calls {
        engine.shared.store.write(|w| w.record_llm_call(&[call])).unwrap();
    }
    let syncing = Arc::clone(&engine);
    std::thread::spawn(move || sync(&syncing));
    (dir, provider, permits, engine, script)
}

/// The briefs' status once `check` holds (5 s at most).
fn briefs_when(engine: &Engine, check: impl Fn(&BriefsStatus) -> bool) -> BriefsStatus {
    super::eventually(|| check(&engine.status().borrow().briefs));
    engine.status().borrow().briefs.clone()
}

fn sorted(mut keys: Vec<gargouille_model::ItemKey>) -> Vec<gargouille_model::ItemKey> {
    keys.sort();
    keys
}

#[test]
fn the_briefs_progress_is_published_as_they_are_written_a_few_at_once() {
    let numbers: Vec<u64> = (1..=6).collect();
    let (_dir, _provider, permits, engine, _script) = held_round(&numbers, 0);

    let status = briefs_when(&engine, |status| {
        status.writing.len() == crate::briefs::CONCURRENT_CALLS
    });
    assert_eq!(
        sorted(status.writing.clone()),
        sorted(vec![key(3), key(4), key(5), key(6)]),
        "the newest first"
    );
    assert_eq!(status.queued, [key(2), key(1)]);
    assert_eq!((status.written, status.total()), (0, 6));

    permits.add_permits(1);
    let status = briefs_when(&engine, |status| status.written == 1 && status.writing.len() == 4);
    assert!(status.writing.contains(&key(2)), "the next one taken");
    assert_eq!((status.queued.clone(), status.total()), (vec![key(1)], 6));

    permits.add_permits(5);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    assert!(row(&engine, 1).brief.unwrap().written.is_some());
}

#[test]
fn a_new_item_is_not_listed_until_its_brief_places_it() {
    let (_dir, _provider, permits, engine, _script) = held_round_of(script(&[1], failed()), &[(1, "fyi")], 0);
    briefs_when(&engine, |status| status.writing == [key(1)]);

    let inbox = list(&engine);
    assert!(inbox.rows.is_empty(), "not listed before its brief (#583)");
    assert_eq!(inbox.sorting, 1, "the inbox says one is being sorted");
    assert!(
        engine.shared.store.read(|r| r.brief(&key(1))).unwrap().is_none(),
        "nothing stored while it waits for its call: nothing shows it"
    );

    permits.add_permits(1);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    let inbox = list(&engine);
    assert_eq!(inbox.sorting, 0);
    let brief = row(&engine, 1).brief.expect("listed once its brief is written");
    assert_eq!(brief.group, Some(BriefGroup::Fyi), "where its brief put it");
}

/// Item `number` as a notification lists it before its own read (#798): its title and reason,
/// its state not known yet, the stored item kept.
fn notified(number: u64) -> gargouille_model::FeedEntry {
    let mut listed = entry(
        number,
        Reason::ReviewRequested,
        Timestamp(100 + i64::try_from(number).unwrap()),
    );
    listed.item.state = gargouille_model::ItemState::Unknown;
    listed.item.author = None;
    listed.keep_stored_item = true;
    listed
}

/// The items Needs you lists, in order: those that need the user, not done, where the inbox's
/// rule puts them ([`crate::agent_group`]).
fn needs_you(engine: &Engine) -> Vec<u64> {
    let mut numbers: Vec<u64> = rows(engine)
        .into_iter()
        .filter(|row| {
            let group = row.brief.as_ref().and_then(|brief| brief.group);
            !row.done
                && row.care == gargouille_model::Care::NeedsMe
                && crate::agent_group(row.care, row.moved, group, true)
                    .is_none_or(|group| group == BriefGroup::NeedsYou)
        })
        .map(|row| match row.item.key.item() {
            gargouille_model::ItemRef::Change(number) => *number,
            _ => unreachable!("only changes"),
        })
        .collect();
    numbers.sort_unstable();
    numbers
}

/// Items 1 and 2 listed in Needs you; then a read listing item 1 again, items 3 to 6 for the
/// first time and no longer item 2, held before it reads the new items (once `release` is sent
/// to, item 6 is read merged). The model puts item 5 in FYI, the others in Needs you; each answer
/// waits for a permit.
fn many_new_notifications() -> (HeldRound, futures::channel::oneshot::Sender<()>) {
    let groups = [
        (1, "needs_you"),
        (2, "needs_you"),
        (3, "needs_you"),
        (4, "needs_you"),
        (5, "fyi"),
    ];
    let round = held_round_of(script(&[1, 2], failed()), &groups, 0);
    let (_, _, permits, engine, script) = &round;
    permits.add_permits(2);
    super::eventually(|| needs_you(engine) == [1, 2] && engine.status().borrow().briefs == BriefsStatus::default());

    let (release, gate) = futures::channel::oneshot::channel();
    let mut merged = entry(6, Reason::ReviewRequested, Timestamp(106));
    merged.item.state = gargouille_model::ItemState::Merged;
    let read: Vec<_> = (3..=5)
        .map(|number| {
            entry(
                number,
                Reason::ReviewRequested,
                Timestamp(100 + i64::try_from(number).unwrap()),
            )
        })
        .chain([merged])
        .collect();
    let mut all = vec![entry(1, Reason::ReviewRequested, Timestamp(101))];
    all.extend(read.clone());
    *script.staged.lock().unwrap() = Some(super::Staged {
        listed: vec![notified(1), notified(3), notified(4), notified(5), notified(6)],
        gate,
        read,
        outcome: Ok(poll(all, "e2")),
    });
    let syncing = Arc::clone(engine);
    std::thread::spawn(move || sync(&syncing));
    // Listed, not read yet.
    super::eventually(|| super::progress(engine) == Some((0, 5)));
    (round, release)
}

/// Many new notifications at once, and one no longer notified (#798): the new ones, listed as
/// their notifications say before their items are read, are held back while the agent sorts them
/// like any new item, so Needs you never lists them to drop them once read; one read as merged
/// goes straight where the rules put it. Only the one no longer notified leaves, at once.
#[test]
fn new_notifications_listed_before_their_items_are_read_wait_for_their_briefs() {
    let ((_dir, _provider, permits, engine, _script), release) = many_new_notifications();
    assert_eq!(
        needs_you(&engine),
        [1],
        "item 2 left; the new ones are not listed before their briefs"
    );
    assert_eq!(list(&engine).sorting, 4, "the agent sorts them");

    // Read: item 6 is merged, the others wait for their briefs.
    release.send(()).unwrap();
    briefs_when(&engine, |status| status.writing.len() == 3);
    assert_eq!(list(&engine).sorting, 3, "still being sorted");
    assert_eq!(needs_you(&engine), [1], "nothing listed then dropped");
    assert_eq!(
        row(&engine, 6).care,
        gargouille_model::Care::Dismissed,
        "merged: placed by the rules at once"
    );

    permits.add_permits(3);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    super::eventually(|| list(&engine).sorting == 0);
    assert_eq!(needs_you(&engine), [1, 3, 4], "item 5 is for the user's information");
}

/// A round of briefs while a feed still reads its new items (another feed's read woke it) does
/// not brief them from what their notifications say: briefed again once read, the model would be
/// asked twice (#798). They wait for their read.
#[test]
fn items_not_read_yet_are_briefed_once_their_feed_has_read_them() {
    let ((_dir, provider, permits, engine, _script), release) = many_new_notifications();
    let asked = provider.anthropic.sent().len();

    // A round of its own, as one woken by another feed's read runs.
    let (done, ended) = std::sync::mpsc::channel();
    let round = engine.retry_briefs();
    std::thread::spawn(move || {
        block_on(round).unwrap();
        done.send(()).unwrap();
    });
    ended
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the round ends: nothing to brief yet");
    assert_eq!(
        provider.anthropic.sent().len(),
        asked,
        "no call for an item not read yet"
    );
    assert_eq!(list(&engine).sorting, 4, "still being sorted");

    release.send(()).unwrap();
    permits.add_permits(3);
    super::eventually(|| list(&engine).sorting == 0);
    assert_eq!(needs_you(&engine), [1, 3, 4]);
}

/// A notification whose item never reads (gone, or behind a sign-in the token lacks) stays as
/// listed, its state unknown. Once its feed's read ends it is read in the background like any item
/// that may be open, then briefed and listed: never held back for good (#798, #630).
#[test]
fn an_item_never_read_is_briefed_once_its_feed_read_ends() {
    let groups = [(3, "needs_you")];
    let (_dir, _provider, permits, engine, script) = held_round_of(script(&[], failed()), &groups, 0);
    permits.add_permits(10);
    super::eventually(|| {
        engine
            .status()
            .borrow()
            .feeds
            .get("inbox")
            .is_some_and(|feed| feed.polls == 1)
    });
    let (release, gate) = futures::channel::oneshot::channel();
    release.send(()).unwrap();
    *script.staged.lock().unwrap() = Some(super::Staged {
        listed: vec![notified(3)],
        gate,
        read: Vec::new(),
        outcome: Ok(poll(vec![notified(3)], "e2")),
    });

    sync(&engine);

    assert_eq!(list(&engine).sorting, 0, "not held back");
    assert_eq!(needs_you(&engine), [3]);
    let three = row(&engine, 3);
    assert_eq!(three.item.state, gargouille_model::ItemState::Unknown, "never read");
    assert!(
        three.brief.is_some_and(|brief| brief.written.is_some()),
        "briefed as it is"
    );
}

/// Without a model nothing is held back: a notification listed before its item is read is
/// placed by the rules at once.
#[test]
fn without_a_model_a_notification_not_read_yet_is_listed_at_once() {
    let dir = TempDir::new();
    providers(&dir, "");
    let script = Arc::new(Script::default());
    let (_release, gate) = futures::channel::oneshot::channel();
    *script.staged.lock().unwrap() = Some(super::Staged {
        listed: vec![notified(3)],
        gate,
        read: Vec::new(),
        outcome: Ok(poll(Vec::new(), "e1")),
    });
    let engine = Arc::new(start(&dir, &script, &Arc::new(Provider::default())));
    let syncing = Arc::clone(&engine);
    std::thread::spawn(move || {
        let _ = block_on(syncing.sync_once());
    });

    super::eventually(|| super::progress(&engine) == Some((0, 1)));
    let inbox = list(&engine);
    assert_eq!(inbox.sorting, 0);
    assert_eq!(needs_you(&engine), [3], "the rules put it in Needs me");
}

/// A read that fails half-way (the quota spent while reading its items) still has what it listed
/// briefed at once, not a poll interval later (#798).
#[test]
fn what_a_read_failing_half_way_listed_is_briefed_at_once() {
    let groups = [(3, "needs_you")];
    let (_dir, _provider, permits, engine, script) = held_round_of(script(&[], failed()), &groups, 0);
    permits.add_permits(10);
    super::eventually(|| {
        engine
            .status()
            .borrow()
            .feeds
            .get("inbox")
            .is_some_and(|feed| feed.polls == 1)
    });
    let (release, gate) = futures::channel::oneshot::channel();
    release.send(()).unwrap();
    *script.staged.lock().unwrap() = Some(super::Staged {
        listed: vec![notified(3)],
        gate,
        read: Vec::new(),
        outcome: Err(gargouille_source::Error::RateLimited { reset_at: None }),
    });

    // Read in the background, as the app does, asked at once; its next round is an hour away.
    engine.sync_in_background();
    super::eventually(|| {
        engine.sync_now();
        script.staged.lock().unwrap().is_none()
    });

    super::eventually(|| list(&engine).sorting == 0 && needs_you(&engine) == [3]);
}

#[test]
fn an_item_queued_behind_others_is_not_listed_before_its_call() {
    let numbers: Vec<u64> = (1..=6).collect();
    let (_dir, _provider, permits, engine, _script) = held_round(&numbers, 0);
    briefs_when(&engine, |status| {
        status.writing.len() == crate::briefs::CONCURRENT_CALLS
    });

    // Behind 4 others: not asked yet, not listed either.
    assert_eq!(rows(&engine), []);
    assert_eq!(list(&engine).sorting, 6);
    permits.add_permits(6);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    assert!(
        row(&engine, 1).brief.unwrap().written.is_some(),
        "then listed with the model's"
    );
    assert_eq!(list(&engine).sorting, 0);
}

#[test]
fn without_a_model_an_item_is_listed_at_once() {
    let dir = TempDir::new();
    providers(&dir, "");
    let script = script(&[1], failed());
    // Its details never read: no brief, not even the rules'.
    *script.in_background.lock().unwrap() = false;
    *script.details_always.lock().unwrap() = None;
    let engine = start(&dir, &script, &Arc::new(Provider::default()));
    block_on(engine.sync_once()).unwrap();

    let inbox = list(&engine);
    assert_eq!(inbox.sorting, 0, "briefs off: the rules place every item");
    assert_eq!(inbox.rows.len(), 1);
}

#[test]
fn an_item_whose_brief_failed_is_listed_where_the_rules_put_it() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    // Off the schema, asked again once: no answer, each call.
    let off = answer(&json!({"title": "No group", "body": "", "why": "", "actions": []}));
    for _ in 0..4 {
        provider.anthropic.on(Method::Post, "/v1/messages", off.clone());
    }
    let engine = start(&dir, &script(&[1, 2], failed()), &provider);
    sync(&engine);

    assert_eq!(sorted(engine.status().borrow().briefs.failed.clone()), [key(1), key(2)]);
    let inbox = list(&engine);
    assert_eq!(inbox.sorting, 0, "not held back through the retries");
    for number in [1, 2] {
        let brief = row(&engine, number).brief.expect("the rules' brief");
        assert_eq!(
            (brief.rule, brief.group, brief.written),
            (Some(BriefRule::ReviewRequested), Some(BriefGroup::NeedsYou), None),
            "where the rules put it"
        );
    }
}

/// Briefs on, item 1 needs the user and its details can't be read (`error`, each time): its brief
/// can't wait for them.
fn details_refused(error: fn() -> gargouille_source::Error) -> (TempDir, Engine) {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Your review is asked", "needs_you", &json!([]))),
    );
    let script = script(&[1], failed());
    *script.details_always.lock().unwrap() = None;
    for _ in 0..4 {
        script.details.lock().unwrap().push_back(Err(error()));
    }
    let engine = start(&dir, &script, &provider);
    sync(&engine);
    (dir, engine)
}

#[test]
fn an_item_whose_details_cannot_be_read_is_briefed_from_its_row_and_listed() {
    let (_dir, engine) = details_refused(|| gargouille_source::Error::NotFound);
    super::eventually(|| list(&engine).sorting == 0);
    let brief = row(&engine, 1).brief.expect("briefed from its row alone");
    assert!(brief.written.is_some(), "the model wrote it without the details");
}

#[test]
fn an_item_of_a_connection_whose_details_are_refused_is_briefed_from_its_row_and_listed() {
    let (_dir, engine) = details_refused(|| gargouille_source::Error::Unauthorized("SSO".into()));
    super::eventually(|| list(&engine).sorting == 0);
    assert!(row(&engine, 1).brief.is_some_and(|brief| brief.written.is_some()));
}

#[test]
fn a_new_notification_and_a_different_brief_move_an_item_even_while_open() {
    let (_dir, provider, permits, engine, script) = held_round(&[1], 0);
    briefs_when(&engine, |status| status.writing == [key(1)]);
    permits.add_permits(1);
    // The round's end, not the brief shown: the status says the brief is written only after it
    // is stored, so a wait for the next one below would read this one's `writing`.
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    assert_eq!(row(&engine, 1).brief.unwrap().group, Some(BriefGroup::NeedsYou));

    // A new notification, the item open in its tab: its details read again, its next brief says
    // it is handled.
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Merged by the release bot", "handled", &json!([]))),
    );
    let mut fresh = failed();
    fresh.push(Section::Description("The release bot takes it from here.".into()));
    *script.details_always.lock().unwrap() = Some(fresh);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(500))], "e2")));
    let syncing = Arc::clone(&engine);
    std::thread::spawn(move || {
        sync(&syncing);
        block_on(syncing.refresh_details(key(1))).unwrap();
    });
    briefs_when(&engine, |status| status.writing == [key(1)]);
    assert_eq!(
        row(&engine, 1).brief.unwrap().group,
        Some(BriefGroup::NeedsYou),
        "listed where its brief put it until the next one: never hidden again"
    );

    permits.add_permits(1);
    super::eventually(|| row(&engine, 1).brief.unwrap().group == Some(BriefGroup::Handled));
    assert_eq!(list(&engine).sorting, 0);
}

#[test]
fn an_item_is_notified_once_its_brief_places_it_in_needs_you() {
    let fresh = Timestamp(Timestamp::now().0 + 60_000);
    let script = script(&[], failed());
    script.polls.lock().unwrap().clear();
    script.polls.lock().unwrap().push_back(Ok(poll(
        vec![
            entry(1, Reason::ReviewRequested, fresh),
            entry(2, Reason::ReviewRequested, Timestamp(fresh.0 + 1)),
        ],
        "e1",
    )));
    // Change 2 is handled; change 1 needs the user. Both are asked at once, in either order.
    let (_dir, provider, permits, engine, script) = held_round_of(script, &[(1, "needs_you"), (2, "handled")], 0);
    let mut notifications = engine.notifications();
    briefs_when(&engine, |status| status.writing.len() == 2);
    // The feed read told what it could before we listened: read what was recorded.
    let told = |number| {
        let version = Timestamp(fresh.0 + i64::try_from(number).unwrap() - 1);
        engine
            .shared
            .store
            .read(|r| r.was_notified(&key(number), version))
            .unwrap()
    };
    assert!(!told(1) && !told(2), "nothing told before it is placed");

    permits.add_permits(2);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    assert!(
        provider.anthropic.unused_on_body().is_empty(),
        "each item got its own answer"
    );
    super::eventually(|| told(1));
    let notification = notifications.try_recv().expect("told once placed");
    assert_eq!(notification.key, key(1));
    assert!(
        notifications.try_recv().is_err(),
        "change 2 was placed out of Needs you"
    );
    assert!(told(1) && !told(2));

    // Updated, asked the same: its brief holds for the new version, which is told at once, not
    // at the next feed read.
    let newer = Timestamp(fresh.0 + 10);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, newer)], "e2")));
    sync(&engine);
    super::eventually(|| engine.shared.store.read(|r| r.was_notified(&key(1), newer)).unwrap());
    assert_eq!(notifications.try_recv().map(|told| told.key), Ok(key(1)));
}

#[test]
fn a_model_brief_stays_until_the_next_one_replaces_it() {
    let (_dir, provider, permits, engine, script) = held_round(&[1], 0);
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Rebase first", "needs_you", &json!([]))),
    );
    briefs_when(&engine, |status| status.writing == [key(1)]);
    permits.add_permits(1);
    // The round's end, not the brief shown: the status says the brief is written only after it
    // is stored, so a wait for the next one below would read this one's `writing`.
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    let first = row(&engine, 1).brief.expect("the model's brief");
    assert!(first.written.is_some(), "written by the model");

    // Opened: its details changed, its brief is written again (#581).
    let mut fresh = failed();
    fresh.push(Section::Description("A fresh comment asks for a rebase.".into()));
    *script.details_always.lock().unwrap() = Some(fresh);
    block_on(engine.refresh_details(key(1))).unwrap();
    let syncing = Arc::clone(&engine);
    std::thread::spawn(move || sync(&syncing));
    briefs_when(&engine, |status| status.writing == [key(1)]);
    assert_eq!(
        row(&engine, 1).brief,
        Some(first.clone()),
        "the model's brief stays while the next is written, not the rules' in its place"
    );

    permits.add_permits(1);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    let next = row(&engine, 1).brief.expect("the next brief");
    assert!(
        next.id > first.id && next.written.is_some(),
        "then replaced by the next one"
    );
}

/// Item 1 briefed by the model, then (once `meanwhile` ran) its details changed and read again:
/// its brief is due again.
fn briefed_then_changed(provider: &Arc<Provider>, meanwhile: impl FnOnce(&Engine)) -> (TempDir, Engine, ItemBrief) {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Checks failed", "needs_you", &json!([]))),
    );
    let script = script(&[1], failed());
    let engine = start(&dir, &script, provider);
    sync(&engine);
    let first = row(&engine, 1).brief.expect("the model's brief");
    assert!(first.written.is_some());
    meanwhile(&engine);
    let mut fresh = failed();
    fresh.push(Section::Description("A fresh comment asks for a rebase.".into()));
    *script.details_always.lock().unwrap() = Some(fresh);
    block_on(engine.refresh_details(key(1))).unwrap();
    (dir, engine, first)
}

#[test]
fn a_brief_written_again_that_fails_leaves_the_earlier_one_shown() {
    let provider = Arc::new(Provider::default());
    let (_dir, engine, first) = briefed_then_changed(&provider, |_| {
        let refused = answer(&written("  \n ", "handled", &json!([])));
        provider.anthropic.on(Method::Post, "/v1/messages", refused);
    });
    sync(&engine);

    let stored = engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    assert_eq!(stored.failure.as_deref(), Some("guard"), "the attempt is stored");
    assert_eq!(engine.status().borrow().briefs.failed, [key(1)], "and told as failed");
    assert_eq!(
        row(&engine, 1).brief,
        Some(first.clone()),
        "the model's earlier brief stays shown, not the rules' (#581)"
    );
    assert!(
        block_on(engine.outcomes(first.id)).unwrap().is_empty(),
        "not ignored: nothing replaced it"
    );
}

#[test]
fn a_brief_due_when_the_days_calls_are_spent_leaves_the_earlier_one_shown() {
    let provider = Arc::new(Provider::default());
    let (_dir, engine, first) = briefed_then_changed(&provider, spend_the_days_calls);
    sync(&engine);

    let stored = engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    assert_eq!(stored.failure.as_deref(), Some("budget"), "waiting for a call");
    assert!(engine.status().borrow().briefs.budget_spent);
    assert_eq!(
        row(&engine, 1).brief,
        Some(first),
        "the model's earlier brief stays shown"
    );
}

/// Records the day's brief calls as sent.
fn spend_the_days_calls(engine: &Engine) {
    let calls: Vec<gargouille_store::NewLlmCall> = (0..crate::briefs::MAX_CALLS_PER_DAY)
        .map(|_| gargouille_store::NewLlmCall {
            at: Timestamp::now(),
            role: "brief".into(),
            provider: "company".into(),
            form: "anthropic".into(),
            model: "claude-haiku-5-5".into(),
            mode: "schema".into(),
            input_tokens: None,
            output_tokens: None,
            duration_ms: 1,
            outcome: "ok".into(),
            error: None,
        })
        .collect();
    for call in calls {
        engine.shared.store.write(|w| w.record_llm_call(&[call])).unwrap();
    }
}

#[test]
fn an_item_updated_keeps_its_brief_shown_until_the_next_one_is_written() {
    let (_dir, provider, permits, engine, script) = held_round(&[1], 0);
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Rebase first", "needs_you", &json!([]))),
    );
    briefs_when(&engine, |status| status.writing == [key(1)]);
    permits.add_permits(1);
    // The round's end, not the brief shown: the status says the brief is written only after it
    // is stored, so a wait for the next one below would read this one's `writing`.
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    let first = row(&engine, 1).brief.expect("the model's brief");
    assert!(first.written.is_some(), "written by the model");

    // A comment: the feed lists it updated, its details changed.
    let mut fresh = failed();
    fresh.push(Section::Description("A fresh comment asks for a rebase.".into()));
    *script.details_always.lock().unwrap() = Some(fresh);
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(500))], "e2")));
    let syncing = Arc::clone(&engine);
    std::thread::spawn(move || {
        sync(&syncing);
        block_on(syncing.refresh_details(key(1))).unwrap();
    });
    briefs_when(&engine, |status| status.writing == [key(1)]);
    assert_eq!(row(&engine, 1).item.updated_at, Timestamp(500));
    assert_eq!(
        row(&engine, 1).brief,
        Some(first.clone()),
        "written for the item as it was, it stays until the next replaces it"
    );

    permits.add_permits(1);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    let next = row(&engine, 1).brief.expect("the next brief");
    assert!(next.id > first.id && next.written.is_some());
}

#[test]
fn the_total_is_what_the_days_calls_allow_and_the_rest_wait() {
    let numbers: Vec<u64> = (1..=6).collect();
    let left = 3;
    let (_dir, provider, permits, engine, _script) = held_round(&numbers, crate::briefs::MAX_CALLS_PER_DAY - left);

    let status = briefs_when(&engine, |status| status.writing.len() == 3);
    assert_eq!(
        (status.queued.clone(), status.total()),
        (Vec::new(), 3),
        "no more than the day allows"
    );
    permits.add_permits(1);
    let status = briefs_when(&engine, |status| status.written == 1);
    assert_eq!(status.total(), 3, "the total does not move");

    permits.add_permits(2);
    let status = briefs_when(&engine, |status| !status.running() && status.budget_spent);
    assert_eq!(
        status,
        BriefsStatus {
            budget_spent: true,
            ..BriefsStatus::default()
        }
    );
    assert_eq!(provider.anthropic.sent().len(), 3);
    let waiting = engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    assert_eq!(
        waiting.failure.as_deref(),
        Some("budget"),
        "the oldest wait for tomorrow"
    );
    assert!(row(&engine, 1).brief.unwrap().rule.is_some(), "with the rules' brief");
}

#[test]
fn an_item_opened_while_a_round_runs_is_briefed_next_from_what_was_just_read() {
    let numbers: Vec<u64> = (1..=6).collect();
    let (_dir, provider, permits, engine, script) = held_round(&numbers, 0);
    briefs_when(&engine, |status| {
        status.writing.len() == crate::briefs::CONCURRENT_CALLS
    });

    // Opened: its details read again, changed since the round began.
    let mut fresh = failed();
    fresh.push(Section::Description("A fresh comment asks for a rebase.".into()));
    *script.details_always.lock().unwrap() = Some(fresh);
    block_on(engine.refresh_details(key(1))).unwrap();
    permits.add_permits(1);
    let status = briefs_when(&engine, |status| status.written == 1 && status.writing.len() == 4);
    assert!(status.writing.contains(&key(1)), "taken next: {status:?}");
    assert_eq!(status.queued, [key(2)]);

    permits.add_permits(5);
    briefs_when(&engine, |status| *status == BriefsStatus::default());
    let asked: Vec<String> = provider
        .anthropic
        .sent()
        .iter()
        .map(|request| request.body.as_ref().map_or_else(String::new, ToString::to_string))
        .filter(|body| body.contains("Change 1"))
        .collect();
    assert_eq!(asked.len(), 1, "asked once");
    assert!(
        asked[0].contains("A fresh comment asks for a rebase."),
        "from the details just read"
    );
}

#[test]
fn failed_briefs_are_told_and_written_again_on_retry() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    let refused = answer(&written("  \n ", "handled", &json!([])));
    provider
        .anthropic
        .on(Method::Post, "/v1/messages", refused.clone())
        .on(Method::Post, "/v1/messages", refused);
    let engine = start(&dir, &script(&[1, 2], failed()), &provider);
    sync(&engine);
    assert_eq!(sorted(engine.status().borrow().briefs.failed.clone()), [key(1), key(2)]);
    assert_eq!(engine.status().borrow().briefs.total(), 0, "none being written");

    for _ in 0..2 {
        provider.anthropic.on(
            Method::Post,
            "/v1/messages",
            answer(&written("Checks failed", "needs_you", &json!([]))),
        );
    }
    block_on(engine.retry_briefs()).unwrap();
    assert!(row(&engine, 1).brief.unwrap().written.is_some(), "written this time");
    assert!(row(&engine, 2).brief.unwrap().written.is_some());
    assert_eq!(engine.status().borrow().briefs, BriefsStatus::default());
}

#[test]
fn a_model_brief_can_move_its_item_out_of_needs_you() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Waits on the release pipeline", "handled", &json!([]))),
    );
    // A review I gave: no rule holds.
    let given = vec![Section::Reviews(
        vec![Review {
            reviewer: "me".into(),
            state: ReviewState::Commented,
            body: None,
            at: None,
            mine: true,
            outdated: false,
            avatar: None,
        }]
        .into(),
    )];
    let script = script(&[1], given);
    script.polls.lock().unwrap().clear();
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::Mention, Timestamp(101))], "e1")));
    let engine = start(&dir, &script, &provider);
    sync(&engine);

    let brief = row(&engine, 1).brief.unwrap();
    assert_eq!(brief.rule, None);
    assert_eq!(brief.group, Some(BriefGroup::Handled));
}

#[test]
fn what_the_user_does_with_a_brief_is_recorded() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Checks failed", "needs_you", &json!([]))),
    );
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);
    let brief = row(&engine, 1).brief.unwrap();

    block_on(engine.record_outcome(brief.id, BriefOutcome::Up)).unwrap();
    block_on(engine.record_outcome(brief.id, BriefOutcome::Accepted("rerun_failed".into()))).unwrap();
    let outcomes = engine.shared.store.read(|r| r.outcomes(brief.id)).unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|outcome| (outcome.kind.as_str(), outcome.detail.as_deref()))
            .collect::<Vec<_>>(),
        [("up", None), ("accepted", Some("rerun_failed"))]
    );
    assert!(block_on(engine.record_outcome(brief.id + 100, BriefOutcome::Down)).is_err());

    // A 👎's answer to what was wrong goes to that 👎, whatever came after it.
    let down = block_on(engine.record_outcome(brief.id, BriefOutcome::Down)).unwrap();
    block_on(engine.record_outcome(brief.id, BriefOutcome::Down)).unwrap();
    block_on(engine.explain_down(down, "Wrong reason".into())).unwrap();
    let details: Vec<_> = engine
        .shared
        .store
        .read(|r| r.outcomes(brief.id))
        .unwrap()
        .into_iter()
        .map(|outcome| outcome.detail)
        .collect();
    assert_eq!(
        details,
        [None, Some("rerun_failed".into()), Some("Wrong reason".into()), None]
    );
}

/// Checks failed, and a merge box whose merge is for head commit `head`.
fn mergeable_at(head: &str) -> Vec<Section> {
    let mut sections = failed();
    sections.push(Section::Merge(gargouille_model::Mergeability {
        status: gargouille_model::MergeStatus::Clean,
        can_merge: true,
        can_bypass: false,
        can_update_branch: false,
        methods: vec![gargouille_model::MergeMethod::Squash],
        head_sha: head.into(),
        auto_merge: false,
        queue: None,
        auto_merge_allowed: true,
        requirements: Vec::new(),
        messages: Vec::new(),
        delete_branch: None,
        can_push: None,
    }));
    sections
}

fn merge_at(head: &str) -> Action {
    Action::Merge {
        method: gargouille_model::MergeMethod::Squash,
        head_sha: head.into(),
        message: None,
        delete_branch: None,
    }
}

#[test]
fn a_push_writes_the_brief_again_with_the_merge_for_the_new_head() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    for _ in 0..2 {
        provider.anthropic.on(
            Method::Post,
            "/v1/messages",
            answer(&written(
                "Ready",
                "needs_you",
                &json!([{"id": "merge_squash", "primary": true}]),
            )),
        );
    }
    let script = script(&[1], mergeable_at("abc"));
    *script.actions.lock().unwrap() = Some(vec![merge_at("abc")]);
    let engine = start(&dir, &script, &provider);
    sync(&engine);
    assert_eq!(row(&engine, 1).brief.unwrap().actions[0].actions, [merge_at("abc")]);

    // Pushed: the same text, another head commit.
    *script.details_always.lock().unwrap() = Some(mergeable_at("def"));
    *script.actions.lock().unwrap() = Some(vec![merge_at("def")]);
    block_on(engine.refresh_details(key(1))).unwrap();
    sync(&engine);
    assert_eq!(provider.anthropic.sent().len(), 2, "briefed again");
    assert_eq!(row(&engine, 1).brief.unwrap().actions[0].actions, [merge_at("def")]);
}

#[test]
fn an_item_whose_connection_is_not_connected_keeps_its_brief() {
    let dir = TempDir::new();
    providers(&dir, "");
    let provider = Arc::new(Provider::default());
    let script = script(&[1], failed());
    let first = {
        let engine = start(&dir, &script, &provider);
        sync(&engine);
        row(&engine, 1).brief.unwrap().id
    };
    // Started again with a model, the connection refused: nothing to brief it with.
    providers(&dir, MODELS);
    script.refused.lock().unwrap().push("fake".into());
    let engine = start(&dir, &script, &provider);
    sync(&engine);
    assert!(provider.anthropic.sent().is_empty(), "no call");
    assert_eq!(
        engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap().id,
        first,
        "the brief stays"
    );
}

#[test]
fn the_item_just_opened_is_briefed_first() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    let numbers: Vec<u64> = (1..=6).collect();
    for _ in &numbers {
        provider.anthropic.on(
            Method::Post,
            "/v1/messages",
            answer(&written("Checks failed", "needs_you", &json!([]))),
        );
    }
    let engine = start(&dir, &script(&numbers, failed()), &provider);
    // The oldest, which a round would reach last.
    crate::briefs::opened(&engine.shared, key(1));
    sync(&engine);
    assert!(
        row(&engine, 1).brief.unwrap().written.is_some(),
        "briefed in the first round"
    );
}

#[test]
fn a_call_goes_to_the_model_it_was_given_and_records_it() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Checks failed", "needs_you", &json!([]))),
    );
    let engine = start(&dir, &script(&[], Vec::new()), &provider);
    // `providers.toml` says claude-haiku-5-5; the round chose another before it changed.
    let chosen = crate::ModelChoice {
        provider: "company".into(),
        model: "claude-opus-5-5".into(),
        form: Some(crate::ApiForm::Anthropic),
        max_tokens: None,
    };
    let offered = gargouille_brief::offered(&[], &[]);
    let prompt = gargouille_brief::prompt("a#1", "text", None, &offered);
    let schema = gargouille_brief::schema(&offered);
    let answer = block_on(engine.spawn(move |shared| {
        Box::pin(async move {
            let answer = crate::models::call(&shared, crate::Role::Brief, &chosen, prompt, schema).await;
            Ok(answer.result.is_ok())
        })
    }))
    .unwrap();
    assert!(answer);
    assert_eq!(
        provider.anthropic.sent()[0].body.as_ref().unwrap()["model"],
        "claude-opus-5-5"
    );
    assert_eq!(
        engine.shared.store.read(|r| r.llm_calls(1)).unwrap()[0].model,
        "claude-opus-5-5"
    );
}

#[test]
fn briefs_are_on_with_a_brief_model() {
    let dir = TempDir::new();
    providers(&dir, "");
    let provider = Arc::new(Provider::default());
    let engine = start(&dir, &script(&[], Vec::new()), &provider);
    assert!(!block_on(engine.briefs_on()).unwrap());
    providers(&dir, MODELS);
    assert!(block_on(engine.briefs_on()).unwrap(), "read anew at each call");
}

#[test]
fn a_model_chosen_briefs_at_once_and_none_stops_it() {
    let dir = TempDir::new();
    providers(&dir, "");
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Checks failed on a renamed task", "needs_you", &json!([]))),
    );
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);
    assert_eq!(row(&engine, 1).brief.unwrap().written, None, "the rules only");
    let mut changes = engine.changes();

    let chosen = crate::ModelChoice {
        provider: "company".into(),
        model: "claude-haiku-5-5".into(),
        form: Some(crate::ApiForm::Anthropic),
        max_tokens: None,
    };
    block_on(engine.providers().set_model(None, Some(chosen.clone()))).unwrap();
    assert_eq!(block_on(engine.providers().models()).unwrap().default, Some(chosen));
    let text = std::fs::read_to_string(dir.0.join("providers.toml")).unwrap();
    assert!(
        text.contains(
            "[models]\ndefault = { provider = \"company\", model = \"claude-haiku-5-5\", form = \"anthropic\" }"
        ),
        "{text}"
    );
    assert!(block_on(engine.briefs_on()).unwrap());
    // Told, so that what follows the briefs reads them again; and briefed without a sync.
    let told = changes.try_recv().unwrap();
    assert_eq!(told.changes[0].entity, crate::Changed::Models);
    super::eventually(|| row(&engine, 1).brief.unwrap().written.is_some());
    assert_eq!(provider.anthropic.sent().len(), 1);

    block_on(engine.providers().set_model(None, None)).unwrap();
    assert!(!block_on(engine.briefs_on()).unwrap());
    let text = std::fs::read_to_string(dir.0.join("providers.toml")).unwrap();
    assert!(!text.contains("[models]"), "{text}");
    // Rules only again: the model's brief is replaced.
    super::eventually(|| row(&engine, 1).brief.unwrap().written.is_none());

    let unknown = crate::ModelChoice {
        provider: "gone".into(),
        model: "m".into(),
        form: None,
        max_tokens: None,
    };
    assert!(matches!(
        block_on(engine.providers().set_model(Some(crate::Role::Brief), Some(unknown))),
        Err(crate::Error::UnknownProvider(id)) if id == "gone"
    ));
}

#[test]
fn removing_a_provider_tells_the_models_changed_only_when_it_had_one() {
    let dir = TempDir::new();
    providers(
        &dir,
        "[[provider]]\nid = \"other\"\nname = \"Other\"\nurl = \"http://localhost:11434\"\n\n[models]\nbrief = { provider = \"company\", model = \"claude-haiku-5-5\" }\n",
    );
    let engine = start(&dir, &script(&[1], failed()), &Arc::new(Provider::default()));
    let mut changes = engine.changes();
    let models_told = |changes: &mut tokio::sync::broadcast::Receiver<crate::Commit>| {
        std::iter::from_fn(|| changes.try_recv().ok()).any(|commit| {
            commit
                .changes
                .iter()
                .any(|change| change.entity == crate::Changed::Models)
        })
    };

    block_on(engine.providers().remove("other".into())).unwrap();
    assert!(!models_told(&mut changes), "no model named it: nothing to brief again");
    block_on(engine.providers().remove("company".into())).unwrap();
    assert!(models_told(&mut changes), "its model went with it");
    assert!(!block_on(engine.briefs_on()).unwrap());
}

#[test]
fn moving_an_item_elsewhere_than_its_brief_says_corrects_it_and_holds() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Waits on the release pipeline", "handled", &json!([]))),
    );
    let engine = start(&dir, &script(&[1], failed()), &provider);
    sync(&engine);
    let brief = row(&engine, 1).brief.unwrap();
    assert!(!row(&engine, 1).moved);

    block_on(engine.move_to(key(1), crate::Care::NeedsMe)).unwrap();
    let outcomes = engine.shared.store.read(|r| r.outcomes(brief.id)).unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|outcome| (outcome.kind.as_str(), outcome.detail.as_deref()))
            .collect::<Vec<_>>(),
        [("corrected", Some("needs_you"))]
    );
    assert!(row(&engine, 1).moved, "the user's move holds");

    // From handled to for your information: corrected too.
    block_on(engine.move_to(key(1), crate::Care::Later)).unwrap();
    // Moved where the brief says (not for the user: handled): nothing to correct.
    block_on(engine.move_to(key(1), crate::Care::Dismissed)).unwrap();
    let outcomes = engine.shared.store.read(|r| r.outcomes(brief.id)).unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|outcome| (outcome.kind.as_str(), outcome.detail.as_deref()))
            .collect::<Vec<_>>(),
        [("corrected", Some("needs_you")), ("corrected", Some("fyi"))]
    );
}

#[test]
fn a_brief_the_item_changed_since_is_not_corrected() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Checks failed", "needs_you", &json!([]))),
    );
    let script = script(&[1], failed());
    let engine = start(&dir, &script, &provider);
    sync(&engine);
    let brief = row(&engine, 1).brief.unwrap();

    // The source changed the item: its brief, written for it as it was, still shows until the
    // next one is written (#581), but is not of the item as it is.
    script
        .polls
        .lock()
        .unwrap()
        .push_back(Ok(poll(vec![entry(1, Reason::ReviewRequested, Timestamp(500))], "e2")));
    super::read_feed(&engine, "inbox");
    assert_eq!(row(&engine, 1).brief, Some(brief.clone()));
    block_on(engine.move_to(key(1), crate::Care::Later)).unwrap();
    assert_eq!(engine.shared.store.read(|r| r.outcomes(brief.id)).unwrap(), []);
}

#[test]
fn a_round_that_writes_a_brief_prunes_the_earlier_ones_no_eval_set_needs() {
    let dir = TempDir::new();
    providers(&dir, "");
    let provider = Arc::new(Provider::default());
    let engine = start(&dir, &script(&[1], failed()), &provider);
    // Item 1's earlier briefs, asked from what it was: one rated, the others let be.
    let earlier = |fingerprint: &str, at: i64| gargouille_store::NewBrief {
        item: key(1),
        version: Timestamp(1),
        fingerprint: fingerprint.into(),
        rule: Some("review_requested".into()),
        group: Some("needs_you".into()),
        actions: "[]".into(),
        written: None,
        call: None,
        failure: None,
        rejected: None,
        call_failures: 0,
        at: Timestamp(at),
    };
    let put = |brief| engine.shared.store.write(|w| w.put_brief(&brief)).unwrap().0;
    let rated = put(earlier("a", 1));
    engine
        .shared
        .store
        .write(|w| w.record_outcome(rated, "down", None, Timestamp(2)))
        .unwrap();
    for (at, fingerprint) in ["b", "c", "d", "e"].into_iter().enumerate() {
        put(earlier(fingerprint, 3 + i64::try_from(at).unwrap()));
    }
    let ids = || -> Vec<i64> {
        engine
            .shared
            .store
            .read(|r| r.item_briefs(&key(1)))
            .unwrap()
            .into_iter()
            .map(|brief| brief.id)
            .collect()
    };
    assert_eq!(ids().len(), 5);

    sync(&engine);
    let latest = row(&engine, 1).brief.expect("briefed again").id;
    let kept = ids();
    assert_eq!(
        kept.len(),
        1 + crate::briefs::KEPT_PER_ITEM,
        "the rated one and the latest few"
    );
    assert_eq!(kept[0], rated);
    assert_eq!(kept.last(), Some(&latest));
}

#[test]
fn an_approval_a_push_made_out_of_date_is_briefed() {
    let dir = TempDir::new();
    providers(&dir, "");
    let provider = Arc::new(Provider::default());
    // My approval, on an earlier commit; no review asked of me.
    let reviews = vec![Section::Reviews(
        vec![Review {
            reviewer: "me".into(),
            state: ReviewState::Approved,
            body: None,
            at: None,
            mine: true,
            outdated: true,
            avatar: None,
        }]
        .into(),
    )];
    let engine = start(&dir, &script(&[1], reviews), &provider);
    sync(&engine);

    let row = row(&engine, 1);
    assert_eq!(row.care, gargouille_model::Care::NeedsMe);
    let brief = row.brief.expect("briefed: it needs me");
    assert_eq!(brief.rule, Some(BriefRule::ApprovalReset));
    assert_eq!(brief.group, Some(BriefGroup::NeedsYou));
}

#[test]
fn a_call_that_failed_waits_longer_each_time_in_a_row() {
    use crate::briefs::{call_due, retry_after};
    use std::time::Duration;

    assert_eq!(retry_after(1), Duration::from_mins(30));
    assert_eq!(retry_after(2), Duration::from_hours(2));
    assert_eq!(retry_after(3), Duration::from_hours(24));
    assert_eq!(retry_after(9), Duration::from_hours(24), "a day at most");
    let at = Timestamp(1_000_000_000);
    let after = |minutes: i64| Timestamp(at.0 + minutes * 60_000);
    assert!(!call_due(1, at, after(29)));
    assert!(call_due(1, at, after(30)));
    assert!(!call_due(2, at, after(119)), "the 2nd waits 2 h");
    assert!(call_due(2, at, after(120)));
    assert!(!call_due(3, at, after(24 * 60 - 1)), "the 3rd a day");
    assert!(call_due(3, at, after(24 * 60)));
    assert!(!call_due(1, at, Timestamp(at.0 - 60_000)), "a clock gone back waits");
}

#[test]
fn failed_calls_in_a_row_are_counted_reset_by_an_answer_and_retry_skips_the_wait() {
    let dir = TempDir::new();
    providers(&dir, MODELS);
    let provider = Arc::new(Provider::default());
    let engine = start(&dir, &script(&[1], failed()), &provider);
    let stored = |engine: &Engine| engine.shared.store.read(|r| r.brief(&key(1))).unwrap().unwrap();
    let down = |provider: &Provider| {
        // The key refused: no answer, and not tried again within the call.
        provider
            .anthropic
            .on(Method::Post, "/v1/messages", gargouille_source::replay::status(401));
    };

    down(&provider);
    sync(&engine);
    assert_eq!(
        (stored(&engine).failure.as_deref(), stored(&engine).call_failures),
        (Some("call"), 1)
    );
    let sent = provider.anthropic.sent().len();
    sync(&engine);
    assert_eq!(provider.anthropic.sent().len(), sent, "waits before asking again");

    // The user's Retry asks at once, whatever the wait.
    down(&provider);
    block_on(engine.retry_briefs()).unwrap();
    assert_eq!(stored(&engine).call_failures, 2);
    down(&provider);
    block_on(engine.retry_briefs()).unwrap();
    assert_eq!(stored(&engine).call_failures, 3);
    assert_eq!(
        engine.status().borrow().briefs.failed,
        [key(1)],
        "still counted as failed"
    );

    provider.anthropic.on(
        Method::Post,
        "/v1/messages",
        answer(&written("Checks failed", "needs_you", &json!([]))),
    );
    block_on(engine.retry_briefs()).unwrap();
    let brief = stored(&engine);
    assert!(brief.written.is_some());
    assert_eq!(
        (brief.failure, brief.call_failures),
        (None, 0),
        "an answer resets the count"
    );
}

#[test]
fn failed_calls_count_again_from_one_once_what_is_asked_changes() {
    use crate::briefs::failures_in_a_row;

    let latest = |fingerprint: &str, failure: Option<&str>, call_failures: u32| gargouille_store::BriefRow {
        id: 1,
        item: key(1),
        version: Timestamp(1),
        fingerprint: fingerprint.into(),
        rule: None,
        group: None,
        actions: "[]".into(),
        written: None,
        call: None,
        failure: failure.map(str::to_owned),
        rejected: None,
        call_failures,
        at: Timestamp(1),
    };
    assert_eq!(failures_in_a_row(None, "a"), 1);
    assert_eq!(failures_in_a_row(Some(&latest("a", Some("call"), 2)), "a"), 3);
    assert_eq!(
        failures_in_a_row(Some(&latest("b", Some("call"), 2)), "a"),
        1,
        "asked from something else"
    );
    assert_eq!(
        failures_in_a_row(Some(&latest("a", Some("guard"), 0)), "a"),
        1,
        "an answer came"
    );
    assert_eq!(failures_in_a_row(Some(&latest("a", None, 0)), "a"), 1);
}

#[test]
fn an_item_is_being_briefed_while_queued_or_written() {
    let status = BriefsStatus {
        queued: vec![key(1)],
        writing: vec![key(2)],
        failed: vec![key(3)],
        ..BriefsStatus::default()
    };
    assert!(status.briefing(&key(1)), "queued");
    assert!(status.briefing(&key(2)), "being written");
    assert!(!status.briefing(&key(3)), "failed: no longer");
    assert!(!status.briefing(&key(4)), "not in the round");
    let being: Vec<&ItemKey> = status.being_briefed().collect();
    assert_eq!(being, [&key(1), &key(2)], "the queued, then those being written");
}
