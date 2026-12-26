//! A link to an item, and what it points at in it.

use crate::ItemKey;

/// A link to an item, as its source reads it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ItemLink {
    /// The item.
    pub key: ItemKey,
    /// What it points at in the item; `None` for the item itself, or for what its source does not
    /// recognise.
    pub target: Option<LinkTarget>,
    /// The link exactly as written.
    pub url: String,
}

/// What a link points at in its item. Said from the link alone: it may be gone, or never have
/// been there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    /// A comment, by its [`Comment::id`](crate::Comment::id). It may be one on the code, where
    /// the source's links don't tell them apart: the source says which may
    /// (`SourceKind::may_be_on_code`).
    Comment(String),
    /// A comment on the code, by its [`Comment::id`](crate::Comment::id) in its
    /// [`ReviewThread`](crate::ReviewThread).
    CodeComment(String),
    /// A review, by its [`Comment::id`](crate::Comment::id) in the conversation.
    Review(String),
    /// The files changed.
    Files,
    /// One of the files changed, by its anchor: opaque, only the source tells which path has it.
    File(String),
    /// One commit, by its id in lower case, maybe shortened.
    Commit(String),
    /// The commits.
    Commits,
}
