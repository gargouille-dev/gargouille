//! The views, opened, and what they show.

use std::sync::Arc;

use gargouille::Workspace;
use gpui_kit::{AnyWindowHandle, TestAppContext};

use super::{Fake, SOURCES_WITH_BOARD, TempDir, click, key, open_workspace, said_label, setup, views_fake, wait_until};

pub fn view_entry(slug: &str) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("view-{slug}").into())
}

pub fn view_row(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("view-row-{}", key(number)).into())
}

pub fn view_card(number: u64) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("view-card-{}", key(number)).into())
}

/// The Views place, once its board is listed.
pub fn open_views(cx: &mut TestAppContext) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>) {
    let (dir, window, workspace, _) = open_views_of(cx, views_fake());
    (dir, window, workspace)
}

/// The Views place on `fake`, once its views are read.
pub fn open_views_of(
    cx: &mut TestAppContext,
    fake: Arc<Fake>,
) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>, Arc<Fake>) {
    open_views_after(cx, fake, |_| {})
}

/// The Views place on `fake`, `before` done in the test's directory first, once its views are
/// read.
pub fn open_views_after(
    cx: &mut TestAppContext,
    fake: Arc<Fake>,
    before: impl FnOnce(&TempDir),
) -> (TempDir, AnyWindowHandle, gpui_kit::Entity<Workspace>, Arc<Fake>) {
    let dir = TempDir::new();
    before(&dir);
    let (window, workspace) = open_workspace(cx, setup(&dir, &fake, SOURCES_WITH_BOARD));
    click(cx, window, "place-views");
    wait_until(cx, window, |window, _| {
        said_label(window, (view_entry("board-roadmap"), "count")).is_some()
            && said_label(window, (view_entry("review_requests"), "count")) == Some("2".into())
    });
    (dir, window, workspace, fake)
}
