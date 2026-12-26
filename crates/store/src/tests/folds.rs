//! The comments the user folded or opened.

use gargouille_model::{Comment, Reason, Section, Timestamp};

use super::{TempDir, entry, item, key, open};
use crate::{Change, CommentFold, Entity};

fn fold(comment: &str, folded: bool) -> CommentFold {
    CommentFold {
        comment: comment.into(),
        folded,
    }
}

#[test]
fn a_comment_folded_or_opened_is_kept_per_item_and_told_as_its_discussion() {
    let dir = TempDir::new();
    let store = open(&dir.db());

    let ((), commit) = store
        .write(|w| w.set_comment_folded(&key(12), &fold("101", false)))
        .unwrap();
    assert_eq!(
        commit.changes,
        [Change {
            entity: Entity::Discussion,
            key: key(12).to_string(),
            from_seq: None,
        }],
        "only what shows the item's discussion reads it again"
    );
    assert_eq!(
        store
            .read(|r| r.changes_since(gargouille_model::Revision(0)))
            .unwrap()
            .into_iter()
            .map(|(_, change)| change)
            .collect::<Vec<_>>(),
        commit.changes,
        "recorded, and read back, as such"
    );
    store
        .write(|w| w.set_comment_folded(&key(12), &fold("102", true)))
        .unwrap();
    store
        .write(|w| w.set_comment_folded(&key(13), &fold("102", false)))
        .unwrap();
    assert_eq!(
        store.read(|r| r.comment_folds(&key(12))).unwrap(),
        [fold("101", false), fold("102", true)]
    );

    // Folded again: the last word holds; the same again changes nothing.
    store
        .write(|w| w.set_comment_folded(&key(12), &fold("101", true)))
        .unwrap();
    let ((), commit) = store
        .write(|w| w.set_comment_folded(&key(12), &fold("101", true)))
        .unwrap();
    assert!(commit.changes.is_empty(), "nothing changed");
    assert_eq!(
        store.read(|r| r.comment_folds(&key(12))).unwrap(),
        [fold("101", true), fold("102", true)]
    );
    assert_eq!(store.read(|r| r.comment_folds(&key(13))).unwrap(), [fold("102", false)]);
    assert_eq!(store.read(|r| r.comment_folds(&key(14))).unwrap(), []);
}

#[test]
fn a_fold_goes_with_its_comment_when_the_item_no_longer_has_it() {
    let dir = TempDir::new();
    let store = open(&dir.db());
    store
        .write(|w| w.put_feed("notifications", "github", &[entry(item(1, 100), Reason::Mention)], true))
        .unwrap();
    let said = |id: &&str| Comment {
        id: (*id).into(),
        author: "codecov[bot]".into(),
        author_is_bot: true,
        body: "Coverage".into(),
        at: Timestamp(10),
        avatar: None,
        review: None,
        on_code: false,
    };
    let discussion = |ids: &[&str]| {
        vec![Section::Discussion(gargouille_model::Discussion {
            comments: ids.iter().map(said).collect(),
            total: u32::try_from(ids.len()).ok(),
        })]
    };
    store
        .write(|w| w.put_details(&key(1), &discussion(&["1", "2"]), None, Timestamp(100), Timestamp(5)))
        .unwrap();
    for id in ["1", "2"] {
        store
            .write(|w| w.set_comment_folded(&key(1), &fold(id, false)))
            .unwrap();
    }
    store
        .write(|w| w.set_comment_folded(&key(2), &fold("1", false)))
        .unwrap();

    // The oldest comment left the discussion (deleted, or older than what is kept).
    store
        .write(|w| w.put_details(&key(1), &discussion(&["2", "3"]), None, Timestamp(101), Timestamp(6)))
        .unwrap();
    assert_eq!(store.read(|r| r.comment_folds(&key(1))).unwrap(), [fold("2", false)]);
    assert_eq!(
        store.read(|r| r.comment_folds(&key(2))).unwrap(),
        [fold("1", false)],
        "another item's are its own"
    );

    // No discussion any more: nothing left to fold.
    store
        .write(|w| w.put_details(&key(1), &[], None, Timestamp(102), Timestamp(7)))
        .unwrap();
    assert_eq!(store.read(|r| r.comment_folds(&key(1))).unwrap(), []);
}
