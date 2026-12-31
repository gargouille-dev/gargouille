//! Gargouille's own components: items, what happens to them, workspaces. Built from the
//! catalogue only.

mod agent;
mod attachment;
mod background;
mod comment_editor;
mod composer;
mod composer_chip;
mod details;
mod facts;
mod field_suggestions;
mod fold;
mod icon;
mod linked;
mod plan_card;
mod question;
mod reference;
mod row;
mod segments;
mod session;
mod settings;
mod source;
mod stack;
mod start;
mod steps_card;
mod subagents;
mod trace;
mod turn;
mod work_card;

pub use agent::{
    AgentState, AgentStatus, Author, Brief, BriefFailed, BriefOff, ContextChip, Conversation, Message, PendingBrief,
    WhatWasWrong, WhatWasWrongLabels,
};
pub use attachment::AttachmentChip;
pub use background::{BackgroundTask, BackgroundTasks};
pub use comment_editor::{CommentEditor, CommentEditorEvent, CommentEditorState, Person};
pub use composer::{Attached, Composer, ComposerEvent, ComposerState, ComposerStatus, Prompt};
pub use composer_chip::ComposerChip;
pub use details::{ItemHeader, LinkedItems, MergeBox, ReviewState, Reviewer};
pub use facts::{
    CheckRow, CheckState, ChecksStatus, Comment, CommentCount, LabelTag, RelativeTime, Segment, TimelineEvent,
};
pub use fold::ChipFoldLabels;
pub use icon::{ItemIcon, StateTag};
pub use linked::{ItemMark, LinkedItem};
pub use plan_card::PlanCard;
pub use question::{QuestionEvent, QuestionForm, QuestionFormState, QuestionLabels};
pub use reference::{ItemCard, ItemChip};
pub use row::ItemRow;
pub use session::SessionRow;
pub use settings::{ConfigMenu, ConfigPicker, ContextUsage};
pub use source::SourceMark;
pub use stack::{
    StackBar, StackBody, StackEntry, StackStrip, StackStripLabels, StackTarget, StackedProgress, StackedStatus,
};
pub use start::{ConversationStart, SessionSetting};
pub use steps_card::{CardStep, StepsCard};
pub use subagents::{PlanBar, SubagentList, SubagentRow};
pub use trace::{LineStatus, Marker, Questionnaire, Trace, TraceLine};
pub use turn::{Confirmation, Plan, tool_icon};
