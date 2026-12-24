//! Reviewing a change: its diff with threads under their lines, the files it touches, the
//! commits the review covers, the review's menu, and the review sent at the end.

mod commits;
mod diff;
mod file_tree;
mod finish;
mod options;
mod reactions;
mod thread;

use std::sync::Arc;

use gpui_kit::{ElementId, SharedString};

pub use commits::{Commit, CommitPicker, CommitPickerLabels, CommitSelection, PointPicker};
pub use diff::{ReviewDiff, ReviewDiffLabels, ReviewDiffState, ReviewFile, ReviewLine, ReviewLines, ReviewPlace};
pub use file_tree::{ChangedFile, FileTree, FileTreeEvent, FileTreeLabels, FileTreeMode, FileTreeState};
pub use finish::{FinishReview, FinishReviewLabels, PendingComment, Verdict};
pub use gargouille_model::Reaction;
pub use options::{ReviewOptions, ReviewOptionsLabels, ThreadVisibility};
pub use reactions::{ReactionCount, Reactions, ReactionsLabels};
pub use thread::{FoldedLabel, ReviewThread, ReviewThreadLabels};

/// The part `part` of the element `id`: "files-tokio/src/lib.rs" for a test to find.
pub(crate) fn child(id: &ElementId, part: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), part.into())
}
