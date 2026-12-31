//! Gargouille's components, on top of gpui-kit.
//!
//! Components are `RenderOnce` builders. They take their colours from the kit's theme roles and
//! their sizes from the [`tokens`]: raw pixels, rems and colours are disallowed methods
//! (`clippy.toml`), numbered size helpers are refused by `cargo xtask check-ui`. Each one renders
//! with an element id, an accessibility role and, where it has one, a label, and has stories
//! with reviewed images (docs/design.md).

mod actions;
mod assets;
mod card;
mod display;
mod forms;
mod island;
mod items;
mod keyboard;
pub mod live;
mod measure;
mod navigation;
mod overlays;
mod review;
#[cfg(feature = "stories")]
pub mod samples;
#[cfg(feature = "stories")]
pub mod stories;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod theme;
pub mod tokens;

pub use actions::{Button, ButtonGroup, ButtonVariant, Kbd, Link, TextLink, Toggle, ToggleGroup};
pub use assets::Assets;
pub use card::Card;
pub use display::{
    Alert, AlertVariant, Avatar, AvatarGroup, Badge, Change, ChangeCounts, Cut, DescriptionList, Diff, DiffStat, Empty,
    Highlight, Hint, HoverAction, Icon, IconSize, IconTone, ImageLoad, ImageLoader, ImageThumbnail, ImagesFrom, Item,
    ItemGroup, ItemSize, ItemVariant, KeyValueItem, Label, Markdown, Progress, SecretLabels, SecretValue, Separator,
    Skeleton, Spinner, Tag, TagVariant, TextImage, change, line_changes, patch_rows, unified_patch,
};
pub use forms::typeahead;
pub use forms::{
    ArgumentList, ArgumentRow, Checkbox, ChoiceCard, Combobox, Field, FieldRow, Form, FormSection, Input, KeyValueList,
    KeyValueRow, LazyOptions, LazySelectEvent, LazySelectState, RadioCard, RadioCards, RadioGroup, SearchList,
    SearchListEvent, SearchListLabels, SearchListRow, SearchListSection, SearchListState, Select, Switch, Textarea,
    ThemePreview,
};
/// The icons components take: Lucide's, those registered in [`Assets`].
pub use gpui_kit::assets::IconName;
pub use gpui_kit::component::IndexPath;
/// The state of the form controls, created by the view that owns them.
pub use gpui_kit::component::combobox::{ComboboxEvent, ComboboxState};
pub use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
pub use gpui_kit::component::message_scroller::MessageScrollerState;
pub use gpui_kit::component::searchable_list::{SearchableListDelegate, SearchableListItem, SearchableVec};
pub use gpui_kit::component::select::{SelectEvent, SelectGroup, SelectState};
pub use island::{ISLAND_GROUP, Island};
pub use items::{
    AgentState, AgentStatus, Attached, AttachmentChip, Author, BackgroundTask, BackgroundTasks, Brief, BriefFailed,
    BriefOff, CardStep, CheckRow, CheckState, ChecksStatus, ChipFoldLabels, Comment, CommentCount, CommentEditor,
    CommentEditorEvent, CommentEditorState, Composer, ComposerChip, ComposerEvent, ComposerState, ComposerStatus,
    ConfigMenu, ConfigPicker, Confirmation, ContextChip, ContextUsage, Conversation, ConversationStart, ItemCard,
    ItemChip, ItemHeader, ItemIcon, ItemMark, ItemRow, LabelTag, LineStatus, LinkedItem, LinkedItems, Marker, MergeBox,
    Message, PendingBrief, Person, Plan, PlanBar, PlanCard, Prompt, QuestionEvent, QuestionForm, QuestionFormState,
    QuestionLabels, Questionnaire, RelativeTime, ReviewState, Reviewer, Segment, SessionRow, SessionSetting,
    SourceMark, StackBar, StackBody, StackEntry, StackStrip, StackStripLabels, StackTarget, StackedProgress,
    StackedStatus, StateTag, StepsCard, SubagentList, SubagentRow, TimelineEvent, Trace, TraceLine, WhatWasWrong,
    WhatWasWrongLabels, tool_icon,
};
pub use navigation::{
    AppFrame, Breadcrumb, Choice, ChosenChange, Collapsible, Document, DocumentHead, Found, FoundPage, FoundState,
    GroupedList, ListBox, ListGroup, ListOption, ListScroll, OptionFocus, PanelHeader, Rail, RailItem, RegionScroll,
    Resizable, SelectionBar, SidePanel, SidePanelWidth, Sidebar, SidebarGroup, SidebarItem, StatusBar, Tab, TabBar,
    TabVariant, TitleBar, TitleBarMode, Toolbar, Tree, TreeEvent, TreeRow, TreeState, ViewSwitch, WindowControlLabels,
};
pub use overlays::{
    AlertDialog, CommandPalette, ContextMenu, Dialog, DialogHandle, DropdownMenu, FocusCommandPalette, HoverCard,
    ImagePreview, ImagePreviewLabels, InfoTip, LargeDialog, Menu, MenuItem, Notification, Popover, PopoverDismiss,
    PopoverSide, PreviewImage, Sheet, Suggestion, SuggestionList, close_dialog, close_sheet, escape_first,
    has_open_dialog, open_alert_dialog, open_dialog, open_image_preview, open_large_dialog, open_sheet,
    push_notification,
};
pub use review::{
    ChangedFile, Commit, CommitPicker, CommitPickerLabels, CommitSelection, FileTree, FileTreeEvent, FileTreeLabels,
    FileTreeMode, FileTreeState, FinishReview, FinishReviewLabels, FoldedLabel, PendingComment, PointPicker, Reaction,
    ReactionCount, Reactions, ReactionsLabels, ReviewDiff, ReviewDiffLabels, ReviewDiffState, ReviewFile, ReviewLine,
    ReviewLines, ReviewOptions, ReviewOptionsLabels, ReviewPlace, ReviewThread, ReviewThreadLabels, ThreadVisibility,
    Verdict,
};
pub use tokens::Tone;
