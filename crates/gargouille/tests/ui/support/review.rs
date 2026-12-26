//! A review: its changes, opened, and what it shows.

use std::sync::Arc;

use gargouille::Workspace;
use gargouille_model::{Reason, Timestamp};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, Window};

use super::{
    Fake, SOURCES, TempDir, actionable_details, click, entry, forge_actions, key, open_workspace, row_id, setup,
    wait_until,
};

pub const FIRST_COMMIT: &str = "1111111111111111111111111111111111111111";

pub const HEAD_COMMIT: &str = "2222222222222222222222222222222222222222";

/// A pull request's changes: two commits, a file with its patch and its thread, a file not
/// shown, and more files than read.
pub fn review_changes() -> gargouille_model::Changes {
    use gargouille_model::{ChangeCommit, ChangedFile, Changes, Comment, FileStatus, FilesLeftOut, ReviewThread, Side};
    let commit = |sha: &str, title: &str| ChangeCommit {
        sha: sha.into(),
        title: title.into(),
        author: Some("ada".into()),
        at: Some(Timestamp(1_000)),
    };
    Changes {
        base: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        head: HEAD_COMMIT.into(),
        commits: vec![
            commit(FIRST_COMMIT, "Release the reference"),
            commit(HEAD_COMMIT, "Add a test"),
        ],
        files: vec![
            ChangedFile {
                path: "src/lib.rs".into(),
                old_path: None,
                status: FileStatus::Modified,
                added: 2,
                removed: 1,
                patch: Some(
                    "@@ -1,3 +1,4 @@\n fn a() {}\n-fn b() {}\n+fn b() -> u8 { 1 }\n+fn c() {}\n fn d() {}\n".into(),
                ),
            },
            ChangedFile {
                path: "assets/logo.png".into(),
                old_path: None,
                status: FileStatus::Added,
                added: 0,
                removed: 0,
                patch: None,
            },
        ],
        threads: vec![ReviewThread {
            id: "t1".into(),
            path: "src/lib.rs".into(),
            side: Side::New,
            line: Some(2),
            start_line: None,
            outdated: false,
            resolved: false,
            comments: vec![Comment {
                id: "401".into(),
                author: "ada".into(),
                author_is_bot: false,
                body: "Why `u8`?".into(),
                at: Timestamp(2_000),
                avatar: None,
                review: None,
                on_code: false,
            }],
        }],
        files_left_out: Some(FilesLeftOut { total: Some(5) }),
    }
}

/// The part `part` of the review's component `id` ("review-finish", "trigger").
pub fn review_part(id: &'static str, part: &str) -> gpui_kit::ElementId {
    gpui_kit::ElementId::NamedChild(Arc::new(gpui_kit::ElementId::from(id)), part.to_owned().into())
}

/// [`open_review_in`], `prepare` writing the agents or changing the source first.
pub fn open_review_with(
    cx: &mut TestAppContext,
    dir: &TempDir,
    fake: &Arc<Fake>,
    prepare: impl FnOnce(&TempDir, &Arc<Fake>),
) -> (AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    *fake.changes.lock().unwrap() = Some(review_changes());
    *fake.entries.lock().unwrap() = vec![entry(1, Reason::ReviewRequested)];
    *fake.details.lock().unwrap() = Some(actionable_details());
    *fake.actions.lock().unwrap() = Some(forge_actions());
    prepare(dir, fake);
    let (window, workspace) = open_workspace(cx, setup(dir, fake, SOURCES));
    wait_until(cx, window, |window, _| window.try_find(row_id(1)).is_some());
    click(cx, window, row_id(1));
    wait_until(cx, window, |window, _| window.try_find("item-review").is_some());
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.find("item-review").label(), Some("Review code"));
    })
    .unwrap();
    click(cx, window, "item-review");
    wait_until(cx, window, |window, _| window.try_find("review-changes").is_some());
    (window, workspace)
}

/// An added file of 120 lines, at `path`.
pub fn long_file(path: &str) -> gargouille_model::ChangedFile {
    let lines: Vec<String> = (1..=120).map(|n| format!("+line {n}\n")).collect();
    gargouille_model::ChangedFile {
        path: path.into(),
        old_path: None,
        status: gargouille_model::FileStatus::Added,
        added: 120,
        removed: 0,
        patch: Some(format!("@@ -0,0 +1,120 @@\n{}", lines.concat())),
    }
}

/// The review's pages: its files at the left, the change's state.
pub fn review_states(
    cx: &mut TestAppContext,
    workspace: &gpui_kit::Entity<Workspace>,
) -> (
    gpui_kit::Entity<gargouille_ui::FileTreeState>,
    gpui_kit::Entity<gargouille_ui::ReviewDiffState>,
) {
    cx.update(|cx| {
        let shell = workspace.read(cx).shell().unwrap().read(cx);
        let page = shell.review(&key(1)).expect("the review is open").read(cx);
        (
            page.tree_state().clone(),
            page.changes_state().expect("the changes are shown").clone(),
        )
    })
}

/// Whether the header of the file at `path` (found by its Viewed box) is inside the change.
pub fn header_in_view(window: &Window, path: &str) -> bool {
    let shown = window.find("review-changes").bounds();
    window
        .try_find(review_part("review-changes", &format!("viewed-{path}")))
        .is_some_and(|header| {
            let at = header.bounds();
            at.top() >= shown.top() && at.bottom() <= shown.bottom()
        })
}
