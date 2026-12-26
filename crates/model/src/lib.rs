//! Gargouille's plain types, shared by the backend and the desktop app.
//!
//! No I/O and no gpui: a source kind fills these types, the store keeps them, the frontends show
//! them. [`agent`] holds the types of sessions with coding agents. A capability a source lacks is visible as a missing `Section` or `Action`, never as
//! source-specific code in the app.

mod action;
pub mod agent;
mod feed;
mod item;
mod key;
mod link;
mod review;
mod section;
mod source;
mod time;
mod untrusted;

pub use action::{Action, ItemEvent, LineComment, MergeMethod, Side, UserAction, Verdict, is_reviewer};
pub use feed::{FeedEntry, Reason};
pub use item::{Care, Item, ItemState, ItemType, Label, StackProgress};
pub use key::{Container, ItemKey, ItemRef, KeyError};
pub use link::{ItemLink, LinkTarget};
pub use review::{
    ChangeCommit, ChangeRange, ChangedFile, Changes, FileStatus, FilesLeftOut, MAX_PATCH, MAX_PATCHES, NewReviewDraft,
    ReviewComment, ReviewDraft, ReviewThread, bound_patches, count_lines, is_commit_id, line_in_patch, patch_excerpt,
    short_commit_id,
};
pub use section::{
    ApprovalRule, ApprovalRuleKind, Branch, ChangeSize, Check, CheckConclusion, CheckStatus, CheckStep, Comment,
    CommentReview, Discussion, Fact, Happened, LATEST_COMMENTS, LATEST_EVENTS, Link, MergeMessage, MergeRequirement,
    MergeRule, MergeStatus, Mergeability, Relation, Review, ReviewState, Reviews, RuleState, Section, SourceEvent,
    Stack, StackPlace, StackedChange, StackedChecks, Transition, change_branches, latest_events, reruns, run_ended,
};
pub use source::{Reaction, SourceIdentity};
pub use time::{Quota, Revision, Timestamp};
pub use untrusted::{defang, fence, is_web_url};
