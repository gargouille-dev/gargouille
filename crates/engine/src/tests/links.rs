//! What a session's agent names in its last message offered for linking, at its turn's end
//! (#1026); at a follow-up's: `git`.

use std::sync::Arc;

use futures::executor::block_on;
use gargouille_model::agent::{LinkState, SessionAbout, SessionKey, StartOptions};
use gargouille_model::{Item, ItemKey, ItemType, Reason, Timestamp};
use gargouille_source::Error as SourceError;

use super::{
    Script, TempDir, entry, eventually, issue, key, poll, read_feed, start_session, start_with_fake_agent_for,
};
use crate::Engine;

/// Issue `number`, as its source gives it.
fn an_issue(number: u64) -> Item {
    Item {
        key: issue(number),
        item_type: ItemType::Issue,
        ..entry(number, Reason::Author, Timestamp(100)).item
    }
}

fn a_change(number: u64) -> Item {
    entry(number, Reason::Author, Timestamp(100)).item
}

/// An engine with changes 1 to 5 stored and a session; what else the source has is `found`.
fn started(dir: &TempDir, script: &Arc<Script>, found: Vec<Item>) -> (Engine, SessionKey) {
    *script.found.lock().unwrap() = found;
    let engine = start_with_fake_agent_for(dir, &[], script, None);
    let entries = (1..=5)
        .map(|number| entry(number, Reason::Author, Timestamp(100)))
        .collect();
    script.polls.lock().unwrap().push_back(Ok(poll(entries, "e1")));
    read_feed(&engine, "inbox");
    eventually(|| block_on(engine.item(key(5))).unwrap().is_some());
    let session = start_session(&engine, dir).unwrap();
    (engine, session)
}

fn prompt(engine: &Engine, session: SessionKey, text: &str) {
    block_on(engine.prompt_text(session, text.into())).unwrap();
}

/// The items offered to `session`: those stored, once its last turn's end is done.
fn offered(engine: &Engine, session: SessionKey) -> Vec<ItemKey> {
    block_on(engine.session_links(session))
        .unwrap()
        .into_iter()
        .filter(|link| link.state == LinkState::Suggested)
        .map(|link| link.item)
        .collect()
}

#[test]
fn only_the_last_message_of_a_turn_offers_what_it_names() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (engine, session) = started(&dir, &script, Vec::new());

    prompt(
        &engine,
        session,
        "/say I look at acme/widget#1 | I updated acme/widget#2.",
    );
    assert_eq!(
        offered(&engine, session),
        [key(2)],
        "the stored one is the pull request"
    );

    // Neither what the user names, nor what an earlier turn's agent did.
    prompt(&engine, session, "and acme/widget#3?");
    assert_eq!(offered(&engine, session), [key(2)]);
}

#[test]
fn a_message_naming_more_than_three_items_offers_none() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (engine, session) = started(&dir, &script, Vec::new());

    // One not stored counts.
    prompt(
        &engine,
        session,
        "/say acme/widget#1, acme/widget#2, acme/widget#3 and acme/widget#40",
    );
    assert_eq!(offered(&engine, session), []);

    // Three, one of them twice.
    let link = "https://example.com/acme/widget/pull/1";
    prompt(
        &engine,
        session,
        &format!("/say acme/widget#1 ({link}), acme/widget#2 and acme/widget#3"),
    );
    assert_eq!(offered(&engine, session), [key(1), key(2), key(3)]);
}

#[test]
fn what_the_session_knows_is_not_offered_again() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (engine, _) = started(&dir, &script, Vec::new());
    let options = StartOptions {
        about: Some(SessionAbout::Item(key(1))),
        ..StartOptions::default()
    };
    let session = block_on(engine.start_session("fake".into(), dir.0.clone(), options)).unwrap();
    block_on(engine.link_items(session, vec![key(2)])).unwrap();
    block_on(engine.dismiss_link(session, key(3))).unwrap();
    let before = block_on(engine.session_links(session)).unwrap();

    prompt(&engine, session, "/say acme/widget#1, acme/widget#2 and acme/widget#3");
    assert_eq!(block_on(engine.session_links(session)).unwrap(), before);
}

/// A number names an issue or a pull request: one not stored is read from its source, which tells.
#[test]
fn an_item_not_stored_is_read_then_offered_as_what_it_is() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (engine, session) = started(&dir, &script, vec![an_issue(20), a_change(21)]);

    // Its source has no 22.
    prompt(
        &engine,
        session,
        "/say I opened acme/widget#22, acme/widget#20 and acme/widget#21",
    );
    eventually(|| offered(&engine, session).len() == 2);
    assert_eq!(offered(&engine, session), [key(21), issue(20)]);
    assert_eq!(
        *script.looked_up.lock().unwrap(),
        [
            issue(22),
            key(22),
            ItemKey::stack("fake", "example.com", "acme/widget", 22),
            issue(20),
            issue(21),
            key(21)
        ]
    );
}

/// What a tool call offers already is not read to tell what the message's number is.
#[test]
fn an_item_a_tool_call_named_too_is_offered_without_being_read() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (engine, session) = started(&dir, &script, vec![an_issue(20), a_change(21)]);

    prompt(
        &engine,
        session,
        "/say tool https://example.com/acme/widget/pull/21 | I opened acme/widget#21 for acme/widget#20",
    );
    // 20, named last, is read last.
    eventually(|| offered(&engine, session).len() == 2);
    assert_eq!(offered(&engine, session), [key(21), issue(20)]);
    assert_eq!(*script.looked_up.lock().unwrap(), [issue(20)]);
}

#[test]
fn an_item_that_cannot_be_read_is_not_offered() {
    let dir = TempDir::new();
    let script = Arc::new(Script::default());
    let (engine, session) = started(&dir, &script, vec![an_issue(20)]);
    *script.lookup_error.lock().unwrap() = Some(SourceError::Unreachable("no network".into()));

    prompt(&engine, session, "/say I opened acme/widget#20");
    eventually(|| !script.looked_up.lock().unwrap().is_empty());
    // Its connection is passed by meanwhile: the next turn offers its own item alone.
    prompt(&engine, session, "/say I updated acme/widget#1");
    assert_eq!(offered(&engine, session), [key(1)]);
}
